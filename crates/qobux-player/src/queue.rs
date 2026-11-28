//! The play queue: what plays, in what order, and what comes next.
//!
//! Shuffle reorders the *upcoming* entries in place, so the queue always
//! shows exactly what will play. The original order is kept and restored
//! when shuffle is turned off. Entries carry a unique id so the same track
//! can be queued twice and still be told apart.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Repeat {
    #[default]
    Off,
    /// Start again from the top after the last entry.
    All,
    /// Repeat the current entry when it ends.
    One,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry<T> {
    pub uid: u64,
    pub item: T,
}

#[derive(Debug, Clone)]
pub struct Queue<T> {
    entries: Vec<Entry<T>>,
    current: Option<usize>,
    repeat: Repeat,
    /// The order before shuffling, as uids; `Some` while shuffled.
    unshuffled: Option<Vec<u64>>,
    next_uid: u64,
    rng: u64,
}

impl<T> Default for Queue<T> {
    fn default() -> Self {
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0x9e37_79b9_7f4a_7c15, |d| d.as_nanos() as u64);
        Self {
            entries: Vec::new(),
            current: None,
            repeat: Repeat::Off,
            unshuffled: None,
            next_uid: 1,
            rng: seed | 1,
        }
    }
}

impl<T> Queue<T> {
    pub fn with_seed(seed: u64) -> Self {
        Self {
            rng: seed | 1,
            ..Self::default()
        }
    }

    pub fn entries(&self) -> &[Entry<T>] {
        &self.entries
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn current(&self) -> Option<usize> {
        self.current
    }

    pub fn current_item(&self) -> Option<&T> {
        self.current
            .and_then(|i| self.entries.get(i))
            .map(|e| &e.item)
    }

    pub fn get(&self, i: usize) -> Option<&T> {
        self.entries.get(i).map(|e| &e.item)
    }

    pub fn repeat(&self) -> Repeat {
        self.repeat
    }

    pub fn set_repeat(&mut self, r: Repeat) {
        self.repeat = r;
    }

    pub fn is_shuffled(&self) -> bool {
        self.unshuffled.is_some()
    }

    fn wrap(&mut self, items: Vec<T>) -> Vec<Entry<T>> {
        items
            .into_iter()
            .map(|item| {
                let uid = self.next_uid;
                self.next_uid += 1;
                Entry { uid, item }
            })
            .collect()
    }

    /// Replace the queue, starting at `start`. If shuffle is on, the start
    /// entry moves to the top and the rest are shuffled after it.
    pub fn set(&mut self, items: Vec<T>, start: usize) {
        self.entries = self.wrap(items);
        self.current = (!self.entries.is_empty()).then(|| start.min(self.entries.len() - 1));
        if self.unshuffled.is_some() {
            self.unshuffled = None;
            self.shuffle_upcoming(true);
        }
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.current = None;
        if self.unshuffled.is_some() {
            self.unshuffled = Some(Vec::new());
        }
    }

    /// The entry to play when the current one ends by itself.
    pub fn next_auto(&self) -> Option<usize> {
        let cur = self.current?;
        match self.repeat {
            Repeat::One => Some(cur),
            _ => self.next_manual(),
        }
    }

    /// The entry the Next button goes to.
    pub fn next_manual(&self) -> Option<usize> {
        let cur = self.current?;
        if cur + 1 < self.entries.len() {
            Some(cur + 1)
        } else if self.repeat != Repeat::Off && !self.entries.is_empty() {
            Some(0)
        } else {
            None
        }
    }

    /// The entry the Previous button goes to.
    pub fn previous(&self) -> Option<usize> {
        let cur = self.current?;
        if cur > 0 {
            Some(cur - 1)
        } else if self.repeat == Repeat::All && !self.entries.is_empty() {
            Some(self.entries.len() - 1)
        } else {
            None
        }
    }

    pub fn set_current(&mut self, i: usize) {
        if i < self.entries.len() {
            self.current = Some(i);
        }
    }

    /// Insert right after the current entry (or at the top if nothing plays).
    pub fn insert_next(&mut self, items: Vec<T>) {
        let at = self.current.map_or(0, |c| c + 1);
        let new = self.wrap(items);
        if let Some(order) = &mut self.unshuffled {
            let after = self
                .current
                .and_then(|c| self.entries.get(c))
                .and_then(|e| order.iter().position(|u| *u == e.uid))
                .map_or(0, |p| p + 1);
            for (k, e) in new.iter().enumerate() {
                order.insert(after + k, e.uid);
            }
        }
        self.entries.splice(at..at, new);
        if self.current.is_none() && !self.entries.is_empty() {
            self.current = Some(0);
        }
    }

    pub fn append(&mut self, items: Vec<T>) {
        let new = self.wrap(items);
        if let Some(order) = &mut self.unshuffled {
            order.extend(new.iter().map(|e| e.uid));
        }
        self.entries.extend(new);
        if self.current.is_none() && !self.entries.is_empty() {
            self.current = Some(0);
        }
    }

    /// Remove an entry. The current entry can't be removed: skip it first.
    pub fn remove(&mut self, i: usize) -> bool {
        if i >= self.entries.len() || Some(i) == self.current {
            return false;
        }
        let e = self.entries.remove(i);
        if let Some(order) = &mut self.unshuffled {
            order.retain(|u| *u != e.uid);
        }
        if let Some(c) = self.current
            && i < c
        {
            self.current = Some(c - 1);
        }
        true
    }

    /// Move entry `from` so it ends up at index `to`.
    pub fn move_entry(&mut self, from: usize, to: usize) {
        let n = self.entries.len();
        if from >= n || to >= n || from == to {
            return;
        }
        let e = self.entries.remove(from);
        self.entries.insert(to, e);
        if let Some(c) = self.current {
            self.current = Some(if c == from {
                to
            } else if from < c && to >= c {
                c - 1
            } else if from > c && to <= c {
                c + 1
            } else {
                c
            });
        }
    }

    pub fn set_shuffle(&mut self, on: bool) {
        match (on, self.unshuffled.is_some()) {
            (true, false) => self.shuffle_upcoming(false),
            (false, true) => self.unshuffle(),
            _ => {}
        }
    }

    /// Shuffle what comes after the current entry. With `move_current_to_top`
    /// the current entry is moved to index 0 first, so every other entry is
    /// still to come.
    fn shuffle_upcoming(&mut self, move_current_to_top: bool) {
        self.unshuffled = Some(self.entries.iter().map(|e| e.uid).collect());
        let mut from = 0;
        if let Some(c) = self.current {
            if move_current_to_top {
                let e = self.entries.remove(c);
                self.entries.insert(0, e);
                self.current = Some(0);
                from = 1;
            } else {
                from = c + 1;
            }
        }
        // Fisher–Yates over the upcoming slice.
        let len = self.entries.len();
        for i in (from + 1..len).rev() {
            let j = from + (self.rand() as usize) % (i - from + 1);
            self.entries.swap(i, j);
        }
    }

    fn unshuffle(&mut self) {
        let Some(order) = self.unshuffled.take() else {
            return;
        };
        let current_uid = self
            .current
            .and_then(|c| self.entries.get(c))
            .map(|e| e.uid);
        let mut by_uid: std::collections::HashMap<u64, Entry<T>> =
            self.entries.drain(..).map(|e| (e.uid, e)).collect();
        self.entries = order.iter().filter_map(|u| by_uid.remove(u)).collect();
        // Anything not in the saved order (shouldn't happen) goes last.
        self.entries.extend(by_uid.into_values());
        self.current = current_uid.and_then(|u| self.entries.iter().position(|e| e.uid == u));
    }

    fn rand(&mut self) -> u64 {
        // xorshift64*
        let mut x = self.rng;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.rng = x;
        x.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items(q: &Queue<u32>) -> Vec<u32> {
        q.entries().iter().map(|e| e.item).collect()
    }

    fn queue(n: u32, start: usize) -> Queue<u32> {
        let mut q = Queue::with_seed(42);
        q.set((1..=n).collect(), start);
        q
    }

    #[test]
    fn next_and_previous_with_repeat() {
        let mut q = queue(3, 0);
        assert_eq!(q.next_auto(), Some(1));
        q.set_current(2);
        assert_eq!(q.next_auto(), None);
        assert_eq!(q.previous(), Some(1));
        q.set_repeat(Repeat::All);
        assert_eq!(q.next_auto(), Some(0));
        q.set_current(0);
        assert_eq!(q.previous(), Some(2));
        q.set_repeat(Repeat::One);
        assert_eq!(q.next_auto(), Some(0), "repeat one replays");
        assert_eq!(q.next_manual(), Some(1), "but Next still advances");
    }

    #[test]
    fn insert_next_append_remove_move() {
        let mut q = queue(4, 1); // 1 [2] 3 4
        q.insert_next(vec![10, 11]);
        assert_eq!(items(&q), [1, 2, 10, 11, 3, 4]);
        q.append(vec![20]);
        assert_eq!(items(&q), [1, 2, 10, 11, 3, 4, 20]);
        assert!(!q.remove(1), "current can't be removed");
        assert!(q.remove(0));
        assert_eq!(q.current(), Some(0));
        assert_eq!(q.current_item(), Some(&2));
        q.move_entry(0, 3); // move the current entry
        assert_eq!(items(&q), [10, 11, 3, 2, 4, 20]);
        assert_eq!(q.current_item(), Some(&2));
        q.move_entry(5, 0); // move something from after to before current
        assert_eq!(items(&q), [20, 10, 11, 3, 2, 4]);
        assert_eq!(q.current_item(), Some(&2));
    }

    #[test]
    fn shuffle_keeps_current_and_restores_order() {
        let mut q = queue(20, 4);
        q.set_shuffle(true);
        assert_eq!(q.current(), Some(4));
        assert_eq!(&items(&q)[..5], [1, 2, 3, 4, 5], "played part untouched");
        assert_ne!(items(&q)[5..], (6..=20).collect::<Vec<_>>());
        let mut sorted = items(&q);
        sorted.sort_unstable();
        assert_eq!(sorted, (1..=20).collect::<Vec<_>>());

        q.set_current(10);
        let playing = *q.current_item().unwrap();
        q.insert_next(vec![99]);
        q.set_shuffle(false);
        let mut expected: Vec<u32> = (1..=20).collect();
        let at = expected.iter().position(|x| *x == playing).unwrap();
        expected.insert(at + 1, 99);
        assert_eq!(items(&q), expected);
        assert_eq!(q.current_item(), Some(&playing));
    }

    #[test]
    fn shuffled_play_starts_with_the_chosen_track() {
        let mut q: Queue<u32> = Queue::with_seed(7);
        q.set_shuffle(true);
        q.set((1..=10).collect(), 6);
        assert_eq!(q.current(), Some(0));
        assert_eq!(q.current_item(), Some(&7));
        q.set_shuffle(false);
        assert_eq!(items(&q), (1..=10).collect::<Vec<_>>());
        assert_eq!(q.current_item(), Some(&7));
    }
}
