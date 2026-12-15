use std::time::Duration;

pub(super) const MAX_RATE: u32 = 60;
const NANOS_PER_SECOND: u64 = 1_000_000_000;

pub(super) fn frame_interval(max_framerate: Option<(u32, u32)>) -> Duration {
    let fastest = NANOS_PER_SECOND / u64::from(MAX_RATE);
    let negotiated = match max_framerate {
        Some((num, denom)) if num > 0 && denom > 0 => {
            NANOS_PER_SECOND * u64::from(denom) / u64::from(num)
        }
        Some(_) | None => fastest,
    };
    Duration::from_nanos(negotiated.max(fastest))
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) struct Ticks {
    pub(super) sent: u64,
    pub(super) without_buffer: u64,
    pub(super) idle: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Tick {
    Idle,
    NoBuffer,
    Sent,
}

impl Ticks {
    pub(super) fn count(&mut self, tick: Tick) {
        match tick {
            Tick::Idle => self.idle += 1,
            Tick::NoBuffer => self.without_buffer += 1,
            Tick::Sent => self.sent += 1,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_interval_follows_the_negotiated_rate_capped_at_sixty() {
        let cases = [
            (Some((60, 1)), 16_666_666),
            (Some((30, 1)), 33_333_333),
            (Some((1, 1)), 1_000_000_000),
            (Some((144, 1)), 16_666_666),
            (Some((240, 1)), 16_666_666),
            (Some((60000, 1001)), 16_683_333),
            (Some((30000, 1001)), 33_366_666),
            (Some((24, 1)), 41_666_666),
            (Some((1, 2)), 2_000_000_000),
            (Some((0, 1)), 16_666_666),
            (Some((60, 0)), 16_666_666),
            (Some((u32::MAX, 1)), 16_666_666),
            (Some((1, u32::MAX)), 4_294_967_295_000_000_000),
            (None, 16_666_666),
        ];
        for (rate, nanos) in cases {
            assert_eq!(
                frame_interval(rate),
                Duration::from_nanos(nanos),
                "rate: {rate:?}"
            );
        }
    }

    #[test]
    fn no_negotiated_rate_ever_ticks_faster_than_sixty_a_second() {
        let fastest = Duration::from_nanos(NANOS_PER_SECOND / u64::from(MAX_RATE));
        for num in [0, 1, 2, 29, 30, 59, 60, 61, 120, 1000, u32::MAX] {
            for denom in [0, 1, 2, 1001, 1000, u32::MAX] {
                let interval = frame_interval(Some((num, denom)));
                assert!(interval >= fastest, "rate {num}/{denom}: {interval:?}");
            }
        }
    }

    #[test]
    fn every_tick_is_counted_once_in_its_bucket() {
        let mut ticks = Ticks::default();
        let sequence = [
            Tick::Idle,
            Tick::Sent,
            Tick::Sent,
            Tick::NoBuffer,
            Tick::Sent,
            Tick::Idle,
        ];
        for tick in sequence {
            ticks.count(tick);
        }
        assert_eq!(
            ticks,
            Ticks {
                sent: 3,
                without_buffer: 1,
                idle: 2,
            }
        );
    }
}
