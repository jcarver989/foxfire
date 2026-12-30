use agent_client_protocol::v2::schema::{self as acp};
use foxfire_acp::conversation::is_plan_entry_finished;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

/// How long a completed plan entry stays on screen before it is dropped, so the
/// user sees the tick before the row disappears.
pub(crate) const GRACE_PERIOD: Duration = Duration::from_secs(3);

/// The agent's current plan, with completed entries expiring after a grace period.
#[derive(Debug)]
pub(crate) struct PlanTracker {
    plan: Option<(acp::PlanId, Vec<acp::PlanEntry>)>,
    /// When each entry was first reported complete. ACP plan entries have no
    /// stable id, so content is the only available identity key.
    completed_at: HashMap<String, Instant>,
    last_tick: Instant,
}

impl Default for PlanTracker {
    fn default() -> Self {
        Self { plan: None, completed_at: HashMap::new(), last_tick: Instant::now() }
    }
}

impl PlanTracker {
    pub(crate) fn sync(&mut self, plan: Option<&acp::PlanItems>, now: Instant) {
        match plan {
            None => self.clear(),
            Some(items) if !self.is_current(items) => self.replace(items.plan_id.clone(), items.entries.clone(), now),
            Some(_) => {}
        }
    }

    fn replace(&mut self, plan_id: acp::PlanId, entries: Vec<acp::PlanEntry>, now: Instant) {
        if self.plan.as_ref().is_none_or(|(current, _)| *current != plan_id) {
            self.completed_at.clear();
        }
        let active_keys: HashSet<_> = entries.iter().map(|entry| entry.content.as_str()).collect();
        self.completed_at.retain(|key, _| active_keys.contains(key.as_str()));
        for entry in &entries {
            if is_plan_entry_finished(&entry.status) {
                self.completed_at.entry(entry.content.clone()).or_insert(now);
            } else {
                self.completed_at.remove(&entry.content);
            }
        }
        self.plan = Some((plan_id, entries));
    }

    /// Entries to draw at `now`, ordered in-progress, then pending, then the
    /// completed ones still inside their grace period.
    pub(crate) fn visible_entries(&self, now: Instant) -> Vec<acp::PlanEntry> {
        let mut visible: Vec<_> = self.entries().iter().filter(|entry| self.is_visible(entry, now)).cloned().collect();
        visible.sort_by_key(|entry| match entry.status {
            acp::PlanEntryStatus::InProgress => 0,
            acp::PlanEntryStatus::Pending => 1,
            _ if is_plan_entry_finished(&entry.status) => 2,
            _ => 3,
        });
        visible
    }

    /// Entries to draw as of the last tick.
    pub(crate) fn current_entries(&self) -> Vec<acp::PlanEntry> {
        self.visible_entries(self.last_tick)
    }

    /// Whether a completed entry is still counting down, which is what keeps the
    /// tick loop running long enough to expire it.
    pub(crate) fn has_completed_in_grace_period(&self) -> bool {
        self.entries()
            .iter()
            .any(|entry| is_plan_entry_finished(&entry.status) && self.is_visible(entry, self.last_tick))
    }

    pub(crate) fn on_tick(&mut self, now: Instant) {
        self.last_tick = now;
    }

    fn clear(&mut self) {
        self.plan = None;
        self.completed_at.clear();
    }

    fn is_current(&self, items: &acp::PlanItems) -> bool {
        self.plan.as_ref().is_some_and(|(plan_id, entries)| *plan_id == items.plan_id && *entries == items.entries)
    }

    fn entries(&self) -> &[acp::PlanEntry] {
        self.plan.as_ref().map_or(&[], |(_, entries)| entries.as_slice())
    }

    fn is_visible(&self, entry: &acp::PlanEntry, now: Instant) -> bool {
        if !is_plan_entry_finished(&entry.status) {
            return true;
        }
        self.completed_at
            .get(&entry.content)
            .is_some_and(|completed_at| now.saturating_duration_since(*completed_at) <= GRACE_PERIOD)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use acp::PlanEntryStatus::{self as Status, Cancelled, Completed, InProgress, Pending};

    /// Drives [`PlanTracker::sync`] with explicit times, which the app takes from the clock.
    #[test]
    fn finished_entries_stay_until_the_end_of_their_own_grace_period() {
        type Update<'a> = (u64, &'a str, &'a [(&'a str, Status)]);
        let cases: [(&[Update<'_>], u64, &[&str], bool); 11] = [
            (&[(0, "a", &[("A", Completed)])], 3000, &["A"], true),
            (&[(0, "a", &[("A", Completed)])], 3001, &[], false),
            (&[(0, "a", &[("A", Cancelled)])], 3001, &[], false),
            (&[(1000, "a", &[("A", Completed)])], 0, &["A"], true),
            (&[(0, "a", &[("P", Pending), ("I", InProgress)])], 103_000, &["I", "P"], false),
            (&[(0, "a", &[("A", Completed)]), (2000, "a", &[("A", Completed)])], 3001, &[], false),
            (&[(0, "a", &[("A", Completed)]), (2000, "a", &[("A", Completed), ("P", Pending)])], 3001, &["P"], false),
            (
                &[(0, "a", &[("A", Completed)]), (1000, "a", &[("A", Pending)]), (2000, "a", &[("A", Completed)])],
                3001,
                &["A"],
                true,
            ),
            (&[(0, "a", &[("A", Completed)]), (1000, "a", &[]), (2000, "a", &[("A", Completed)])], 3001, &["A"], true),
            (
                &[(0, "a", &[("A", Completed)]), (2000, "b", &[("A", Cancelled), ("B", Pending)])],
                4000,
                &["B", "A"],
                true,
            ),
            (&[(0, "a", &[("A", Completed)]), (2000, "b", &[("A", Cancelled), ("B", Pending)])], 6000, &["B"], false),
        ];
        let start = Instant::now();
        for (updates, at, visible, counting_down) in cases {
            let mut tracker = PlanTracker::default();
            for &(sent, plan_id, entries) in updates {
                let entries = entries.iter().map(|(content, status)| {
                    acp::PlanEntry::new(*content, acp::PlanEntryPriority::Medium, status.clone())
                });
                let plan = acp::PlanItems::new(plan_id.to_string(), entries.collect());
                tracker.sync(Some(&plan), start + Duration::from_millis(sent));
            }
            tracker.on_tick(start + Duration::from_millis(at));
            let contents: Vec<_> = tracker.current_entries().into_iter().map(|entry| entry.content).collect();
            assert_eq!(contents, visible, "{updates:?} at {at}ms");
            assert_eq!(tracker.has_completed_in_grace_period(), counting_down, "{updates:?} at {at}ms");
        }
    }
}
