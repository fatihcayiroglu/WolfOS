//! WolfBrowser's history of one tab. No network, HTML, URL parsing,
//! or origin authorization is provided here.
//! A successful completion means the caller accepted the navigation; a
//! loader must validate addresses and redirects.
extern crate alloc;

use alloc::{string::String, vec::Vec};
use core::sync::atomic::{AtomicU64, Ordering};

pub const MAX_HISTORY: usize = 32;
pub const MAX_TARGET_BYTES: usize = 2048;

static NEXT_TAB: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NavigationError {
    InvalidTarget,
    NoHistoryEntry,
    IdExhausted,
    StaleTicket,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ticket {
    tab: u64,
    sequence: u64,
}

enum Action {
    New(String),
    Traverse(usize),
}

struct Pending {
    ticket: Ticket,
    action: Action,
}

/// One tab's state, owned by the user-space event loop.
/// Tickets are unique within this process; do not persist them across restart.
pub struct TabNavigation {
    tab: u64,
    sequence: u64,
    history: Vec<String>,
    cursor: Option<usize>,
    pending: Option<Pending>,
}

impl TabNavigation {
    pub fn new() -> Result<Self, NavigationError> {
        let tab = NEXT_TAB
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
            .map_err(|_| NavigationError::IdExhausted)?;
        Ok(Self {
            tab,
            sequence: 0,
            history: Vec::new(),
            cursor: None,
            pending: None,
        })
    }

    pub fn current(&self) -> Option<&str> {
        self.cursor.and_then(|i| self.history.get(i)).map(String::as_str)
    }

    pub fn history_len(&self) -> usize {
        self.history.len()
    }

    pub fn can_back(&self) -> bool {
        self.cursor.is_some_and(|i| i > 0)
    }

    pub fn can_forward(&self) -> bool {
        self.cursor.is_some_and(|i| i + 1 < self.history.len())
    }

    /// The page that is shown calls its place something else.
    pub fn rename(&mut self, target: &str) {
        if !target.is_empty() && target.len() <= MAX_TARGET_BYTES && !target.chars().any(char::is_control)
            && let Some(here) = self.cursor.and_then(|i| self.history.get_mut(i))
        {
            *here = String::from(target);
        }
    }

    /// Targets are opaque strings, not validated URLs or security origins.
    /// Bound storage and refuse control characters before replacing a request.
    pub fn begin(&mut self, target: &str) -> Result<Ticket, NavigationError> {
        if target.is_empty()
            || target.len() > MAX_TARGET_BYTES
            || target.chars().any(char::is_control)
        {
            return Err(NavigationError::InvalidTarget);
        }
        self.start(Action::New(String::from(target)))
    }

    pub fn back(&mut self) -> Result<Ticket, NavigationError> {
        let i = self.cursor.and_then(|i| i.checked_sub(1))
            .ok_or(NavigationError::NoHistoryEntry)?;
        self.start(Action::Traverse(i))
    }

    pub fn forward(&mut self) -> Result<Ticket, NavigationError> {
        let i = self.cursor.filter(|&i| i + 1 < self.history.len())
            .ok_or(NavigationError::NoHistoryEntry)?;
        self.start(Action::Traverse(i + 1))
    }

    fn start(&mut self, action: Action) -> Result<Ticket, NavigationError> {
        let sequence = self.sequence.checked_add(1)
            .ok_or(NavigationError::IdExhausted)?;
        let ticket = Ticket { tab: self.tab, sequence };
        self.sequence = sequence;
        self.pending = Some(Pending { ticket, action });
        Ok(ticket)
    }

    pub fn target(&self, ticket: Ticket) -> Result<&str, NavigationError> {
        let pending = self.pending.as_ref()
            .filter(|p| p.ticket == ticket)
            .ok_or(NavigationError::StaleTicket)?;
        match &pending.action {
            Action::New(s) => Ok(s.as_str()),
            Action::Traverse(i) => self.history.get(*i)
                .map(String::as_str).ok_or(NavigationError::NoHistoryEntry),
        }
    }

    /// History changes only on a successful completion of the current ticket.
    /// Failure/cancellation consumes the ticket without changing history.
    /// A new request supersedes any pending request.
    pub fn finish(&mut self, ticket: Ticket, success: bool) -> Result<(), NavigationError> {
        if self.pending.as_ref().map(|p| p.ticket) != Some(ticket) {
            return Err(NavigationError::StaleTicket);
        }
        let pending = self.pending.take().ok_or(NavigationError::StaleTicket)?;
        if !success {
            return Ok(());
        }
        match pending.action {
            Action::New(target) => {
                self.history.truncate(self.cursor.map_or(0, |i| i + 1));
                if self.history.len() == MAX_HISTORY {
                    self.history.remove(0);
                }
                self.history.push(target);
                self.cursor = Some(self.history.len() - 1);
            }
            Action::Traverse(i) => self.cursor = Some(i),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn visit(tab: &mut TabNavigation, target: &str) {
        let ticket = tab.begin(target).unwrap();
        assert_eq!(tab.target(ticket), Ok(target));
        tab.finish(ticket, true).unwrap();
    }

    #[test]
    fn a_place_gets_another_name() {
        let mut tab = TabNavigation::new().unwrap();
        tab.rename("https://a.example/");
        assert_eq!(tab.current(), None);
        visit(&mut tab, "https://a.example/");
        visit(&mut tab, "https://a.example/b");
        tab.rename("https://a.example/c");
        tab.rename("a\nb");
        assert_eq!((tab.current(), tab.history_len()), (Some("https://a.example/c"), 2));
        let back = tab.back().unwrap();
        tab.finish(back, true).unwrap();
        assert_eq!(tab.current(), Some("https://a.example/"));
    }

    #[test]
    fn commit_and_traverse() {
        let mut tab = TabNavigation::new().unwrap();
        assert_eq!(tab.current(), None);
        assert_eq!(tab.back(), Err(NavigationError::NoHistoryEntry));
        visit(&mut tab, "https://a.example/");
        visit(&mut tab, "https://b.example/");
        let back = tab.back().unwrap();
        assert_eq!(tab.target(back), Ok("https://a.example/"));
        assert_eq!(tab.current(), Some("https://b.example/"));
        tab.finish(back, true).unwrap();
        assert!(tab.can_forward());
        let forward = tab.forward().unwrap();
        tab.finish(forward, true).unwrap();
        assert_eq!(tab.current(), Some("https://b.example/"));
        assert_eq!(tab.history_len(), 2);
        assert!(!tab.can_forward());
    }

    #[test]
    fn failed_navigation_preserves_forward_history() {
        let mut tab = TabNavigation::new().unwrap();
        visit(&mut tab, "a");
        visit(&mut tab, "b");
        let back = tab.back().unwrap();
        tab.finish(back, true).unwrap();
        let new = tab.begin("c").unwrap();
        tab.finish(new, false).unwrap();
        assert_eq!(tab.current(), Some("a"));
        assert!(tab.can_forward());
        visit(&mut tab, "d");
        assert_eq!(tab.history_len(), 2);
        assert!(!tab.can_forward());
    }

    #[test]
    fn stale_replayed_and_foreign_results_refuse() {
        let mut a = TabNavigation::new().unwrap();
        let mut b = TabNavigation::new().unwrap();
        let stale = a.begin("old").unwrap();
        let current = a.begin("new").unwrap();
        let foreign = b.begin("other").unwrap();
        assert_eq!(a.finish(stale, true), Err(NavigationError::StaleTicket));
        assert_eq!(a.finish(foreign, true), Err(NavigationError::StaleTicket));
        assert_eq!(a.target(foreign), Err(NavigationError::StaleTicket));
        assert_eq!(a.current(), None);
        a.finish(current, true).unwrap();
        assert_eq!(a.finish(current, true), Err(NavigationError::StaleTicket));
        assert_eq!(a.current(), Some("new"));
        assert_eq!(b.target(foreign), Ok("other"));
    }

    #[test]
    fn invalid_targets_do_not_supersede_pending() {
        let mut tab = TabNavigation::new().unwrap();
        let ticket = tab.begin("valid").unwrap();
        for bad in ["", "bad\nurl", "bad\0url"] {
            assert_eq!(tab.begin(bad), Err(NavigationError::InvalidTarget));
        }
        let too_long = "x".repeat(MAX_TARGET_BYTES + 1);
        assert_eq!(tab.begin(&too_long), Err(NavigationError::InvalidTarget));
        assert_eq!(tab.target(ticket), Ok("valid"));
        tab.finish(ticket, true).unwrap();
    }

    #[test]
    fn history_is_bounded_and_oldest_entry_is_evicted() {
        let mut tab = TabNavigation::new().unwrap();
        visit(&mut tab, "oldest");
        for _ in 0..MAX_HISTORY {
            visit(&mut tab, "retained");
        }
        assert_eq!(tab.history_len(), MAX_HISTORY);
        for _ in 1..MAX_HISTORY {
            let t = tab.back().unwrap();
            tab.finish(t, true).unwrap();
        }
        assert_eq!(tab.current(), Some("retained"));
        assert!(!tab.can_back());
        assert_eq!(tab.back(), Err(NavigationError::NoHistoryEntry));
    }

    #[test]
    fn cancelled_traversal_and_exhaustion_preserve_state() {
        let mut tab = TabNavigation::new().unwrap();
        visit(&mut tab, "a");
        visit(&mut tab, "b");
        let back = tab.back().unwrap();
        tab.finish(back, false).unwrap();
        assert_eq!(tab.current(), Some("b"));
        let pending = tab.begin("pending").unwrap();
        tab.sequence = u64::MAX;
        assert_eq!(tab.begin("overflow"), Err(NavigationError::IdExhausted));
        assert_eq!(tab.target(pending), Ok("pending"));
        assert_eq!(tab.current(), Some("b"));
    }

    #[test]
    fn byte_bound_accepts_exact_limit() {
        let mut tab = TabNavigation::new().unwrap();
        let exact = "é".repeat(MAX_TARGET_BYTES / 2);
        let ticket = tab.begin(&exact).unwrap();
        assert_eq!(tab.target(ticket), Ok(exact.as_str()));
        assert_eq!(tab.begin(&(exact + "x")), Err(NavigationError::InvalidTarget));
    }
}
