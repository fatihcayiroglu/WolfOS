//! Multi-connector display mode manager (pure, allocation-free, no I/O).
//!
//! Composes per-connector verified-mode catalogs
//! ([`crate::display_mode_catalog`]) into one multi-monitor surface
//! without weakening any of their rules: a mode is selectable here only
//! when its own connector's catalog proves it *and* every entry in that
//! catalog belongs to this connector's scanout (checked at attach — a
//! catalog is otherwise scanout-agnostic, and the same catalog value
//! must never serve two connectors). Generations are per-connector and
//! strictly increasing across hotplug detach/reattach *through this
//! manager instance*: reattach can never resurrect a stale generation,
//! but catalog/plan copies held outside the manager remain usable by
//! their own rules, so callers must re-validate `generation()` before
//! applying or confirming a plan after a detach. Mode-change
//! plans/rollback stay independent per connector.
//!
//! The manager invents no modes and proves none itself. Automatic
//! primary selection picks, among attached connectors, the largest
//! proven mode each connector automatically chooses; ties go to the
//! lowest connector index, deterministically. Extended/mirrored layout
//! policy, scaling and hotplug hardware events remain future stages:
//! the live driver feeds generations through attach/detach.
#![allow(dead_code)]

use crate::display_mode_catalog::{
    CatalogError, ModeCatalog, ModeChangePlan, ModeEntry,
};
use crate::display_mode_policy::UserChoice;

/// VirtIO-GPU exposes at most sixteen scanouts/connectors.
pub const MAX_CONNECTORS: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MultiError {
    InvalidConnector,
    AlreadyPresent,
    Absent,
    /// Attach generation did not increase past this connector's last
    /// seen generation. Reattach must use a fresh generation so stale
    /// holders can never become valid again.
    StaleGeneration,
    /// The catalog carries an entry proven for a different scanout
    /// than the connector it is being attached to.
    ScanoutMismatch,
    Catalog(CatalogError),
}

impl MultiError {
    pub const fn label(self) -> &'static str {
        match self {
            Self::InvalidConnector => "invalid_connector",
            Self::AlreadyPresent => "already_present",
            Self::Absent => "absent",
            Self::StaleGeneration => "stale_generation",
            Self::ScanoutMismatch => "scanout_mismatch",
            Self::Catalog(error) => error.label(),
        }
    }
}

impl From<CatalogError> for MultiError {
    fn from(error: CatalogError) -> Self {
        Self::Catalog(error)
    }
}

// Not Clone/Copy: this is a multi-KiB aggregate (16 catalogs), and a
// copied manager would silently fork generation-floor state.
pub struct MultiDisplay {
    catalogs: [Option<ModeCatalog>; MAX_CONNECTORS],
    /// Last generation ever attached per connector, retained across
    /// detach so generations only ever move forward.
    last_generations: [u64; MAX_CONNECTORS],
}

impl MultiDisplay {
    pub const fn new() -> Self {
        Self {
            catalogs: [None; MAX_CONNECTORS],
            last_generations: [0; MAX_CONNECTORS],
        }
    }

    fn slot(connector: u8) -> Result<usize, MultiError> {
        let index = usize::from(connector);
        if index >= MAX_CONNECTORS {
            return Err(MultiError::InvalidConnector);
        }
        Ok(index)
    }

    /// Attach a connector with its verified-mode catalog. The catalog
    /// generation must be strictly greater than any generation this
    /// connector has ever had here (hotplug reattach included), and
    /// every entry in the catalog must belong to this connector's
    /// scanout: catalogs are scanout-agnostic values, so without this
    /// check a mode proven for scanout 1 could be selected, planned
    /// and reported as primary under connector 0, and one catalog copy
    /// could serve two connectors at once.
    pub fn attach(
        &mut self,
        connector: u8,
        catalog: ModeCatalog,
    ) -> Result<(), MultiError> {
        let index = Self::slot(connector)?;
        if self.catalogs[index].is_some() {
            return Err(MultiError::AlreadyPresent);
        }
        if catalog
            .entries()
            .iter()
            .any(|entry| entry.scanout != connector)
        {
            return Err(MultiError::ScanoutMismatch);
        }
        let generation = catalog.generation();
        if generation <= self.last_generations[index] {
            return Err(MultiError::StaleGeneration);
        }
        self.catalogs[index] = Some(catalog);
        self.last_generations[index] = generation;
        Ok(())
    }

    /// Detach (hotplug-remove) a connector and return its catalog.
    /// Selections made under its generations stop resolving here
    /// immediately; the generation floor is retained.
    pub fn detach(&mut self, connector: u8) -> Result<ModeCatalog, MultiError> {
        let index = Self::slot(connector)?;
        self.catalogs[index]
            .take()
            .ok_or(MultiError::Absent)
    }

    pub fn is_attached(&self, connector: u8) -> bool {
        Self::slot(connector)
            .map(|index| self.catalogs[index].is_some())
            .unwrap_or(false)
    }

    pub fn attached_count(&self) -> usize {
        self.catalogs.iter().filter(|c| c.is_some()).count()
    }

    pub fn generation(&self, connector: u8) -> Result<u64, MultiError> {
        let index = Self::slot(connector)?;
        self.catalogs[index]
            .map(|catalog| catalog.generation())
            .ok_or(MultiError::Absent)
    }

    /// Total host-verified selectable modes across attached connectors.
    pub fn selectable_total(&self) -> usize {
        self.catalogs
            .iter()
            .flatten()
            .map(|catalog| catalog.selectable_count())
            .sum()
    }

    fn catalog(&self, connector: u8) -> Result<&ModeCatalog, MultiError> {
        let index = Self::slot(connector)?;
        self.catalogs[index].as_ref().ok_or(MultiError::Absent)
    }

    /// Delegate one connector's verified choice. Generation and proof
    /// rules are entirely the catalog's.
    pub fn choose(
        &self,
        connector: u8,
        generation: u64,
        choice: UserChoice,
    ) -> Result<ModeEntry, MultiError> {
        Ok(self.catalog(connector)?.choose(generation, choice)?)
    }

    /// Delegate one connector's transactional mode-change plan. Each
    /// connector rolls back independently to its own previous mode.
    pub fn plan_change(
        &self,
        connector: u8,
        generation: u64,
        current: ModeEntry,
        choice: UserChoice,
        confirmation_token: u64,
        now_ms: u64,
    ) -> Result<Option<ModeChangePlan>, MultiError> {
        Ok(self.catalog(connector)?.plan_change(
            generation,
            current,
            choice,
            confirmation_token,
            now_ms,
        )?)
    }

    /// The automatic primary output: the largest-area mode among each
    /// attached connector's own automatic choice. Ties keep the lowest
    /// connector index. Connectors with no selectable mode are skipped;
    /// `None` when no connector can prove any mode.
    pub fn automatic_primary(&self) -> Option<(u8, ModeEntry)> {
        let mut best: Option<(u8, ModeEntry)> = None;
        for (index, slot) in self.catalogs.iter().enumerate() {
            let Some(catalog) = slot else { continue };
            let Ok(entry) = catalog.choose(catalog.generation(), UserChoice::AUTOMATIC)
            else {
                continue;
            };
            let replace = match best {
                None => true,
                Some((_, current)) => entry.area() > current.area(),
            };
            if replace {
                best = Some((index as u8, entry));
            }
        }
        best
    }
}

impl Default for MultiDisplay {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::display_mode_catalog::Attestation;
    use crate::display_mode_policy::{RefreshChoice, ResolutionChoice};

    fn proven(scanout: u8, width: u32, height: u32) -> ModeEntry {
        Attestation::for_test(0x574f_0001, width, height, 0x1234_5678)
            .entry(scanout)
    }

    fn catalog(generation: u64, entries: &[ModeEntry]) -> ModeCatalog {
        let mut catalog = ModeCatalog::new(generation).unwrap();
        for entry in entries {
            catalog.record(*entry).unwrap();
        }
        catalog
    }

    fn exact(width: u32, height: u32) -> UserChoice {
        UserChoice {
            resolution: ResolutionChoice::Exact { width, height },
            refresh: RefreshChoice::Automatic,
        }
    }

    #[test]
    fn attach_detach_and_generation_floor_across_hotplug() {
        let mut display = MultiDisplay::new();
        let cat = catalog(7, &[proven(0, 1024, 768)]);
        assert_eq!(display.attach(0, cat), Ok(()));
        assert!(display.is_attached(0));
        assert_eq!(display.attached_count(), 1);
        assert_eq!(display.generation(0), Ok(7));
        // Double attach and out-of-range connector fail closed.
        assert_eq!(
            display.attach(0, catalog(8, &[proven(0, 800, 600)])),
            Err(MultiError::AlreadyPresent),
        );
        assert_eq!(
            display.attach(16, catalog(1, &[proven(0, 800, 600)])),
            Err(MultiError::InvalidConnector),
        );
        assert!(!display.is_attached(16));
        assert_eq!(display.generation(16), Err(MultiError::InvalidConnector));
        assert_eq!(display.detach(3).err(), Some(MultiError::Absent));

        // Hotplug removal drops the connector immediately.
        let removed = display.detach(0).unwrap();
        assert_eq!(removed.generation(), 7);
        assert!(!display.is_attached(0));
        assert_eq!(display.choose(0, 7, UserChoice::AUTOMATIC),
                   Err(MultiError::Absent));

        // Reattach at the same or an older generation is refused: stale
        // holders must never become valid again.
        assert_eq!(
            display.attach(0, catalog(7, &[proven(0, 1024, 768)])),
            Err(MultiError::StaleGeneration),
        );
        assert_eq!(
            display.attach(0, catalog(3, &[proven(0, 1024, 768)])),
            Err(MultiError::StaleGeneration),
        );
        assert_eq!(
            display.attach(0, catalog(8, &[proven(0, 1920, 1080)])),
            Ok(()),
        );
        // Choices under the pre-hotplug generation are stale now.
        assert_eq!(
            display.choose(0, 7, UserChoice::AUTOMATIC),
            Err(MultiError::Catalog(CatalogError::StaleConnector)),
        );
        assert_eq!(
            display.choose(0, 8, exact(1920, 1080)).unwrap().width,
            1920,
        );
        // Error labels stay stable for serial evidence.
        assert_eq!(MultiError::StaleGeneration.label(), "stale_generation");
        assert_eq!(MultiError::Absent.label(), "absent");
        assert_eq!(
            MultiError::Catalog(CatalogError::StaleConnector).label(),
            "stale_connector",
        );
    }

    #[test]
    fn scanout_binding_is_enforced_at_attach() {
        let mut display = MultiDisplay::new();
        // A catalog proven for scanout 1 can never attach as connector 0.
        let foreign = catalog(8, &[proven(1, 1280, 720)]);
        assert_eq!(
            display.attach(0, foreign),
            Err(MultiError::ScanoutMismatch),
        );
        assert!(!display.is_attached(0));
        // One foreign entry poisons the whole attach, even mixed with
        // correctly bound entries.
        let mixed = catalog(8, &[proven(0, 1024, 768), proven(1, 1280, 720)]);
        assert_eq!(
            display.attach(0, mixed),
            Err(MultiError::ScanoutMismatch),
        );
        assert!(!display.is_attached(0));
        // The same catalog value cannot serve two connectors: attaching
        // its scanout-0 copy to connector 1 is a mismatch, and the
        // failed attach must not move connector 1's generation floor.
        let shared = catalog(8, &[proven(0, 1920, 1080)]);
        assert_eq!(display.attach(0, shared), Ok(()));
        assert_eq!(
            display.attach(1, shared),
            Err(MultiError::ScanoutMismatch),
        );
        assert_eq!(
            display.attach(1, catalog(8, &[proven(1, 1280, 720)])),
            Ok(()),
        );
        assert_eq!(MultiError::ScanoutMismatch.label(), "scanout_mismatch");
        // Invalid connector indices fail identically on every entry point.
        assert_eq!(
            display.choose(16, 8, UserChoice::AUTOMATIC),
            Err(MultiError::InvalidConnector),
        );
        let current = display.choose(0, 8, exact(1920, 1080)).unwrap();
        assert_eq!(
            display.plan_change(16, 8, current, exact(1024, 768), 1, 0),
            Err(MultiError::InvalidConnector),
        );
        assert_eq!(
            display.detach(16).err(),
            Some(MultiError::InvalidConnector),
        );
    }

    #[test]
    fn per_connector_choices_and_rollbacks_are_independent() {
        let mut display = MultiDisplay::new();
        display
            .attach(0, catalog(10, &[proven(0, 1920, 1080), proven(0, 1024, 768)]))
            .unwrap();
        display
            .attach(1, catalog(20, &[proven(1, 1280, 720), proven(1, 800, 600)]))
            .unwrap();
        assert_eq!(display.attached_count(), 2);
        assert_eq!(display.selectable_total(), 4);

        // Same-resolution request resolves per connector, never crossed.
        assert_eq!(
            display.choose(0, 10, exact(1024, 768)).unwrap().scanout,
            0,
        );
        assert_eq!(
            display.choose(1, 20, exact(800, 600)).unwrap().scanout,
            1,
        );
        // A mode proven only on connector 1 is unproven on connector 0.
        assert_eq!(
            display.choose(0, 10, exact(1280, 720)),
            Err(MultiError::Catalog(CatalogError::UnprovenGpuTiming)),
        );
        // Connector 1's generation does not authorize connector 0.
        assert_eq!(
            display.choose(0, 20, UserChoice::AUTOMATIC),
            Err(MultiError::Catalog(CatalogError::StaleConnector)),
        );

        // Transactional plans stay on their own connector with their own
        // rollback target.
        let current0 = display.choose(0, 10, exact(1920, 1080)).unwrap();
        let plan0 = display
            .plan_change(0, 10, current0, exact(1024, 768), 99, 1_000)
            .unwrap()
            .unwrap();
        assert_eq!(plan0.rollback_target(), current0);
        assert_eq!(plan0.requested.width, 1024);
        let current1 = display.choose(1, 20, exact(1280, 720)).unwrap();
        let plan1 = display
            .plan_change(1, 20, current1, exact(800, 600), 77, 5_000)
            .unwrap()
            .unwrap();
        assert_eq!(plan1.rollback_target(), current1);
        assert_eq!(plan1.connector_generation, 20);
        // Asking connector 1 for connector 0's mode refuses outright.
        assert_eq!(
            display.plan_change(1, 20, current1, exact(1920, 1080), 78, 5_000),
            Err(MultiError::Catalog(CatalogError::UnprovenGpuTiming)),
        );
    }

    #[test]
    fn automatic_primary_is_largest_proven_with_lowest_connector_tiebreak() {
        let mut display = MultiDisplay::new();
        assert_eq!(display.automatic_primary(), None);
        display
            .attach(2, catalog(5, &[proven(2, 1024, 768)]))
            .unwrap();
        display
            .attach(0, catalog(9, &[proven(0, 1920, 1080), proven(0, 1024, 768)]))
            .unwrap();
        // Largest proven area across connectors wins.
        let (connector, entry) = display.automatic_primary().unwrap();
        assert_eq!(connector, 0);
        assert_eq!((entry.width, entry.height), (1920, 1080));

        // Equal largest areas: lowest connector index wins, regardless
        // of attach order.
        let mut tied = MultiDisplay::new();
        tied.attach(3, catalog(1, &[proven(3, 1920, 1080)])).unwrap();
        tied.attach(1, catalog(1, &[proven(1, 1920, 1080)])).unwrap();
        let (connector, _) = tied.automatic_primary().unwrap();
        assert_eq!(connector, 1);

        // A connector whose catalog proves nothing is skipped, and a
        // device-reported-only entry never becomes primary.
        let mut empty = MultiDisplay::new();
        empty.attach(0, ModeCatalog::new(4).unwrap()).unwrap();
        let mut dev_only = ModeCatalog::new(6).unwrap();
        dev_only
            .record(ModeEntry::device_reported(
                1,
                3840,
                2160,
                crate::display_mode_catalog::RefreshEvidence::Unavailable,
            ))
            .unwrap();
        empty.attach(1, dev_only).unwrap();
        assert_eq!(empty.automatic_primary(), None);
        assert_eq!(empty.selectable_total(), 0);

        // Detaching the primary promotes the next connector.
        display.detach(0).unwrap();
        let (connector, entry) = display.automatic_primary().unwrap();
        assert_eq!(connector, 2);
        assert_eq!(entry.width, 1024);
    }
}
