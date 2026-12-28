//! How WolfGPU picks the backend that runs its submissions (ADR-0394).
//!
//! WolfGPU's core (ADR-0380) owns resources, queues and fences; a backend
//! does the work. Three kinds exist or are planned: the software renderer,
//! which every machine has; VirtIO-GPU's 2D path, which only moves pixels
//! the CPU drew to a scanout and accelerates nothing; and hardware queues
//! of a real GPU, written from the vendor's open documentation. A backend
//! that reaches memory by DMA may only run while the kernel reports its
//! device isolated by an IOMMU with revocation proven (ADR-0387); until
//! then the policy falls back to one that does not, so a security gate can
//! never be traded for speed. Vulkan, OpenGL and DirectX are not backends:
//! they may only ever be layers above WolfGPU for outside programs.

use crate::display_features::Features;

/// What a backend is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The CPU renderer: always present, no DMA.
    Software,
    /// A card's 2D engine, told what to do through its registers: it moves
    /// and fills pixels in the card's own memory, without DMA (ADR-0466).
    Engine2d,
    /// VirtIO-GPU 2D: CPU-drawn pixels moved to a scanout by DMA.
    VirtioGpu2d,
    /// A GPU's own command queues, by DMA.
    Hardware,
}

/// What a backend can do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Caps {
    pub kind: Kind,
    /// It draws WolfGFX lists itself, not only shows their pixels.
    pub draws: bool,
    /// It runs WolfShader programs.
    pub shaders: bool,
    /// It reaches memory by DMA.
    pub dma: bool,
    /// The largest side of a resource it takes.
    pub max_side: u16,
}

impl Caps {
    pub const SOFTWARE: Self = Self { kind: Kind::Software, draws: true, shaders: true, dma: false, max_side: 4096 };

    /// A card's 2D engine whose surfaces are at most `max_side` wide.
    pub const fn engine_2d(max_side: u16) -> Self {
        Self { kind: Kind::Engine2d, draws: false, shaders: false, dma: false, max_side }
    }
}

/// What drives a screen, and what it has done: for `gpu` in WolfTerminal.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// The adapter; empty without a screen.
    pub name: &'static str,
    /// Bytes of its own memory, if it says.
    pub memory: u64,
    /// Its 2D engine works, and the desktop is painted beside the picture
    /// shown.
    pub engine: bool,
    pub beside: bool,
    pub fills: u64,
    pub copies: u64,
    /// Pixels it filled or copied.
    pub pixels: u64,
    pub resets: u32,
    /// Pictures shown at a refresh, and those shown without having seen one.
    pub shown: u64,
    pub untimed: u64,
    /// Windows whose pixels it moved.
    pub moved: u64,
    /// What the screen on it says it can do.
    pub screen: Features,
}

/// What a submission needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Need {
    pub draws: bool,
    pub shaders: bool,
    pub side: u16,
}

/// The kernel's word on the device behind a DMA backend.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Isolation {
    /// No IOMMU domain, or one whose revocation is not proven.
    Unproven,
    /// Isolated, every mapping revocable with completion evidence.
    Proven,
}

fn fits(caps: &Caps, need: Need) -> bool {
    (!need.draws || caps.draws) && (!need.shaders || caps.shaders) && need.side <= caps.max_side && need.side > 0
}

/// The backend to run `need` on: the first in `available`, in order of
/// preference, that can do it and is allowed to. A DMA backend is allowed
/// only with `Isolation::Proven` for its device. `None` when nothing can,
/// such as a side no backend takes.
pub fn choose(available: &[(Caps, Isolation)], need: Need) -> Option<usize> {
    available
        .iter()
        .position(|(caps, isolation)| fits(caps, need) && (!caps.dma || *isolation == Isolation::Proven))
}

#[cfg(test)]
mod tests {
    use super::*;

    const GPU: Caps = Caps { kind: Kind::Hardware, draws: true, shaders: true, dma: true, max_side: 16384 };
    const SCANOUT: Caps = Caps { kind: Kind::VirtioGpu2d, draws: false, shaders: false, dma: true, max_side: 4096 };
    const DRAW: Need = Need { draws: true, shaders: true, side: 1024 };

    #[test]
    fn a_dma_backend_runs_only_on_a_proven_isolated_device() {
        let machine = [(GPU, Isolation::Unproven), (Caps::SOFTWARE, Isolation::Unproven)];
        assert_eq!(choose(&machine, DRAW), Some(1));
        let isolated = [(GPU, Isolation::Proven), (Caps::SOFTWARE, Isolation::Unproven)];
        assert_eq!(choose(&isolated, DRAW), Some(0));
    }

    #[test]
    fn a_backend_must_do_what_is_asked() {
        let machine = [(SCANOUT, Isolation::Proven), (Caps::SOFTWARE, Isolation::Unproven)];
        // The 2D path draws nothing, so drawing falls to software.
        assert_eq!(choose(&machine, DRAW), Some(1));
        let present = Need { draws: false, shaders: false, side: 1024 };
        assert_eq!(choose(&machine, present), Some(0));
        // Larger than any backend takes, or empty: nothing.
        assert_eq!(choose(&machine, Need { side: 8192, ..DRAW }), None);
        assert_eq!(choose(&machine, Need { side: 0, ..DRAW }), None);
        let big = [(GPU, Isolation::Proven), (Caps::SOFTWARE, Isolation::Unproven)];
        assert_eq!(choose(&big, Need { side: 8192, ..DRAW }), Some(0));
    }

    #[test]
    fn a_2d_engine_shows_pictures_and_draws_none() {
        // It needs no isolation: it cannot reach system memory.
        let machine = [(Caps::engine_2d(4080), Isolation::Unproven), (Caps::SOFTWARE, Isolation::Unproven)];
        let present = Need { draws: false, shaders: false, side: 3840 };
        assert_eq!(choose(&machine, present), Some(0));
        assert_eq!(choose(&machine, DRAW), Some(1));
        assert_eq!(choose(&machine, Need { side: 4096, ..present }), Some(1));
    }

    #[test]
    fn software_is_always_there() {
        assert!(!Caps::SOFTWARE.dma);
        assert_eq!(choose(&[(Caps::SOFTWARE, Isolation::Unproven)], DRAW), Some(0));
        assert_eq!(choose(&[], DRAW), None);
    }
}
