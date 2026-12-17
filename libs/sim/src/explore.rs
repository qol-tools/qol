use std::collections::HashMap;
use std::hash::Hash;

pub trait Explorable: Clone + Eq + Hash {
    fn actor_count(&self) -> usize;

    fn actor_name(&self, actor: usize) -> String;

    fn stepped(&self, actor: usize) -> Option<Self>;
}

pub struct Exploration<S> {
    pub ends: Vec<S>,
    came_from: HashMap<S, Option<(S, usize)>>,
}

impl<S: Explorable> Exploration<S> {
    pub fn order_to(&self, end: &S) -> Vec<String> {
        let mut names = Vec::new();
        let mut at = end;
        while let Some(Some((before, actor))) = self.came_from.get(at) {
            names.push(before.actor_name(*actor));
            at = before;
        }
        names.reverse();
        names
    }
}

pub fn explore<S: Explorable>(start: S, max_states: usize) -> Exploration<S> {
    let mut came_from = HashMap::new();
    came_from.insert(start.clone(), None);
    let mut ends = Vec::new();
    let mut pending = vec![start];
    while let Some(state) = pending.pop() {
        let mut moved = false;
        for actor in 0..state.actor_count() {
            let Some(next) = state.stepped(actor) else {
                continue;
            };
            moved = true;
            if came_from.contains_key(&next) {
                continue;
            }
            assert!(
                came_from.len() < max_states,
                "exploration passed {max_states} states; shrink the scenario"
            );
            came_from.insert(next.clone(), Some((state.clone(), actor)));
            pending.push(next);
        }
        if !moved {
            ends.push(state);
        }
    }
    Exploration { ends, came_from }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Debug, PartialEq, Eq, Hash)]
    struct Counter {
        value: u32,
        writers: [Writer; 2],
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    enum Writer {
        Idle,
        Read(u32),
        Done,
    }

    impl Explorable for Counter {
        fn actor_count(&self) -> usize {
            self.writers.len()
        }

        fn actor_name(&self, actor: usize) -> String {
            format!("writer {actor}")
        }

        fn stepped(&self, actor: usize) -> Option<Self> {
            let mut next = self.clone();
            next.writers[actor] = match self.writers[actor] {
                Writer::Idle => Writer::Read(self.value),
                Writer::Read(seen) => {
                    next.value = seen + 1;
                    Writer::Done
                }
                Writer::Done => return None,
            };
            Some(next)
        }
    }

    fn counter() -> Counter {
        Counter {
            value: 0,
            writers: [Writer::Idle; 2],
        }
    }

    #[test]
    fn every_order_is_tried_so_the_lost_update_is_found() {
        let exploration = explore(counter(), 64);
        let mut values: Vec<u32> = exploration.ends.iter().map(|end| end.value).collect();
        values.sort_unstable();
        values.dedup();
        assert_eq!(
            values,
            vec![1, 2],
            "both writers add one, and one order loses an update"
        );
    }

    #[test]
    fn a_bad_end_names_the_order_that_reached_it() {
        let exploration = explore(counter(), 64);
        let lost = exploration
            .ends
            .iter()
            .find(|end| end.value == 1)
            .expect("one order loses an update");
        let order = exploration.order_to(lost);
        assert_eq!(order.len(), 4, "two reads and two writes: {order:?}");
        assert_ne!(
            order[0], order[1],
            "both writers read before either wrote: {order:?}"
        );
    }

    #[test]
    fn every_end_is_reported_once_however_many_orders_reach_it() {
        let exploration = explore(counter(), 64);
        assert_eq!(exploration.ends.len(), 2, "ends: {:?}", exploration.ends);
    }

    #[test]
    #[should_panic(expected = "shrink the scenario")]
    fn a_scenario_past_its_state_limit_fails_loudly() {
        explore(counter(), 4);
    }
}
