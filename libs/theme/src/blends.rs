use qol_color::mix_rgb;

use crate::{floored_step, Ground, Grounds, SystemPalette};

const SPOKEN: f32 = 0.86;
const MARK_TEXT: f32 = 0.6;
const MARK_KEY: f32 = 0.3;
const CURSOR_FLOOR: f64 = 3.0;
const LIT_CARD: f32 = 0.31;
const TINT_RESTING: f32 = 0.06;
const TINT_LIT: f32 = 0.14;

impl Ground {
    pub fn spoken(&self) -> u32 {
        mix_rgb(self.bg, self.ink, SPOKEN)
    }

    pub fn mark_text(&self) -> u32 {
        self.mark_toward_ink(MARK_TEXT)
    }

    pub fn mark_key(&self) -> u32 {
        self.mark_toward_ink(MARK_KEY)
    }

    pub fn cursor(&self) -> u32 {
        floored_step(self.mark, self.ink, 0, self.bg, CURSOR_FLOOR).unwrap_or(self.ink)
    }

    pub fn mark_toward_ink(&self, amount: f32) -> u32 {
        mix_rgb(self.mark, self.ink, amount)
    }
}

impl Grounds {
    pub fn selected_text(&self, on: Ground) -> (u32, u32) {
        if on.mark == on.ink {
            return (on.mark, on.on_mark);
        }
        (self.band.bg, self.band.ink)
    }
}

impl SystemPalette {
    pub fn lit_card(&self, lit: f32) -> u32 {
        let chosen = mix_rgb(self.accent_fill_base, self.accent, LIT_CARD);
        mix_rgb(self.surface_raised, chosen, lit)
    }

    pub fn tinted_panel(&self, lit: f32) -> u32 {
        let tint = TINT_RESTING + (TINT_LIT - TINT_RESTING) * lit;
        mix_rgb(self.surface_raised, self.accent, tint)
    }
}
