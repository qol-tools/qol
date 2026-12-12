pub(crate) const MAX_FRAMES: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Claim {
    Ready(usize),
    Empty(usize),
}

#[derive(Debug)]
struct Slot<T> {
    item: Option<T>,
    attached: bool,
}

#[derive(Debug)]
pub(super) struct Pool<T> {
    slots: Vec<Slot<T>>,
}

impl<T> Pool<T> {
    pub(super) fn new() -> Self {
        Self { slots: Vec::new() }
    }

    pub(super) fn seed(&mut self, item: T) -> Option<usize> {
        if self.slots.len() >= MAX_FRAMES {
            return None;
        }
        self.slots.push(Slot {
            item: Some(item),
            attached: false,
        });
        Some(self.slots.len() - 1)
    }

    pub(super) fn claim(&mut self) -> Option<Claim> {
        if let Some(index) = self.slots.iter().position(|slot| !slot.attached) {
            let slot = &mut self.slots[index];
            slot.attached = true;
            return Some(match slot.item {
                Some(_) => Claim::Ready(index),
                None => Claim::Empty(index),
            });
        }
        if self.slots.len() >= MAX_FRAMES {
            return None;
        }
        self.slots.push(Slot {
            item: None,
            attached: true,
        });
        Some(Claim::Empty(self.slots.len() - 1))
    }

    pub(super) fn fill(&mut self, index: usize, item: T) -> Option<T> {
        match self.slots.get_mut(index) {
            Some(slot) if slot.attached && slot.item.is_none() => {
                slot.item = Some(item);
                None
            }
            Some(_) | None => Some(item),
        }
    }

    pub(super) fn release(&mut self, index: usize) -> bool {
        match self.slots.get_mut(index) {
            Some(slot) if slot.attached => {
                slot.attached = false;
                true
            }
            Some(_) | None => false,
        }
    }

    pub(super) fn attached(&self, index: usize) -> Option<&T> {
        self.slots
            .get(index)
            .filter(|slot| slot.attached)
            .and_then(|slot| slot.item.as_ref())
    }

    pub(super) fn items(&self) -> impl Iterator<Item = &T> {
        self.slots.iter().filter_map(|slot| slot.item.as_ref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Step {
        Claim(Option<Claim>),
        Fill(usize, bool),
        Release(usize, bool),
    }

    fn run(pool: &mut Pool<usize>, steps: &[Step]) {
        for (number, step) in steps.iter().enumerate() {
            match *step {
                Step::Claim(expected) => {
                    assert_eq!(pool.claim(), expected, "step {number}: {step:?}")
                }
                Step::Fill(index, stored) => assert_eq!(
                    pool.fill(index, index + 100).is_none(),
                    stored,
                    "step {number}: {step:?}"
                ),
                Step::Release(index, released) => {
                    assert_eq!(pool.release(index), released, "step {number}: {step:?}")
                }
            }
        }
    }

    #[test]
    fn the_seeded_frame_is_handed_out_first_and_kept_across_releases() {
        let mut pool = Pool::new();
        assert_eq!(pool.seed(7), Some(0));
        run(
            &mut pool,
            &[
                Step::Claim(Some(Claim::Ready(0))),
                Step::Claim(Some(Claim::Empty(1))),
                Step::Fill(1, true),
                Step::Fill(1, false),
                Step::Claim(Some(Claim::Empty(2))),
                Step::Release(0, true),
                Step::Release(0, false),
                Step::Claim(Some(Claim::Ready(0))),
                Step::Release(2, true),
                Step::Claim(Some(Claim::Empty(2))),
                Step::Release(9, false),
                Step::Fill(9, false),
            ],
        );
        assert_eq!(pool.attached(0), Some(&7));
        assert_eq!(pool.attached(1), Some(&101));
        assert_eq!(pool.attached(2), None);
        assert_eq!(pool.items().copied().collect::<Vec<_>>(), vec![7, 101]);
    }

    #[test]
    fn a_released_frame_is_not_handed_out_until_claimed_again() {
        let mut pool = Pool::new();
        pool.seed(7);
        assert_eq!(pool.attached(0), None);
        run(
            &mut pool,
            &[Step::Claim(Some(Claim::Ready(0))), Step::Release(0, true)],
        );
        assert_eq!(pool.attached(0), None);
        assert_eq!(pool.items().count(), 1);
    }

    #[test]
    fn the_pool_holds_at_most_sixteen_frames() {
        let mut pool = Pool::new();
        for index in 0..MAX_FRAMES {
            run(
                &mut pool,
                &[
                    Step::Claim(Some(Claim::Empty(index))),
                    Step::Fill(index, true),
                ],
            );
        }
        run(
            &mut pool,
            &[
                Step::Claim(None),
                Step::Release(5, true),
                Step::Claim(Some(Claim::Ready(5))),
                Step::Claim(None),
            ],
        );
        assert_eq!(pool.seed(1), None);
        assert_eq!(pool.items().count(), MAX_FRAMES);
    }

    #[test]
    fn a_frame_that_failed_to_build_frees_its_slot() {
        let mut pool: Pool<usize> = Pool::new();
        run(
            &mut pool,
            &[
                Step::Claim(Some(Claim::Empty(0))),
                Step::Release(0, true),
                Step::Claim(Some(Claim::Empty(0))),
            ],
        );
        assert_eq!(pool.items().count(), 0);
    }
}
