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
