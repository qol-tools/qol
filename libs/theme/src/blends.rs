use qol_color::mix_rgb;

use crate::{
    floored_mix, floored_step, status_look, Ground, Grounds, StatusTone, SystemPalette,
    GROUND_SOFT_FLOOR, GROUND_SOFT_MIX,
};

const SPOKEN: f32 = 0.86;
const MARK_TEXT: f32 = 0.6;
const MARK_KEY: f32 = 0.3;
const CURSOR_FLOOR: f64 = 3.0;
const LIT_CARD: f32 = 0.31;
const TINT_RESTING: f32 = 0.06;
const TINT_LIT: f32 = 0.14;
const LIT_HUE: f32 = 0.5;

impl Ground {
    pub fn on_mark_soft(&self) -> u32 {
        floored_mix(self.mark, self.on_mark, GROUND_SOFT_MIX, GROUND_SOFT_FLOOR)
    }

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
    pub fn all(&self) -> [Ground; 6] {
        [
            self.pane,
            self.rail,
            self.band,
            self.menu,
            self.attention,
            self.invalid,
        ]
    }

    pub fn word_tones(&self, system: SystemPalette) -> Vec<(u32, u32)> {
        let ink = system.text_primary;
        let mut tones: Vec<(u32, u32)> = Vec::new();
        let mut add = |rest: u32, lit: u32| {
            if rest != lit && tones.iter().all(|(known, _)| *known != rest) {
                tones.push((rest, lit));
            }
        };
        for ground in self.all() {
            add(ground.soft, ink);
            add(ground.faint, ink);
            add(ground.on_mark_soft(), ground.on_mark);
        }
        add(system.solid_soft(), system.solid_ink);
        let named = [
            system.success,
            system.info,
            system.warning,
            system.warning_ink,
            system.danger,
            system.danger_ink,
            system.accent,
            system.accent_ink,
            self.pane.mark_text(),
            self.pane.mark_key(),
        ];
        let spoken = self
            .all()
            .into_iter()
            .flat_map(|ground| StatusTone::ALL.map(|tone| status_look(tone, ground, system).ink));
        for hue in named.into_iter().chain(spoken) {
            add(hue, mix_rgb(hue, ink, LIT_HUE));
        }
        tones
    }

    pub fn selected_text(&self, on: Ground) -> (u32, u32) {
        if on.mark == on.ink {
            return (on.mark, on.on_mark);
        }
        (self.band.bg, self.band.ink)
    }
}

impl SystemPalette {
    pub fn solid_soft(&self) -> u32 {
        floored_mix(
            self.solid_fill,
            self.solid_ink,
            GROUND_SOFT_MIX,
            GROUND_SOFT_FLOOR,
        )
    }

    pub fn lit_card(&self, lit: f32) -> u32 {
        let chosen = mix_rgb(self.accent_fill_base, self.accent, LIT_CARD);
        mix_rgb(self.surface_raised, chosen, lit)
    }

    pub fn tinted_panel(&self, lit: f32) -> u32 {
        let tint = TINT_RESTING + (TINT_LIT - TINT_RESTING) * lit;
        mix_rgb(self.surface_raised, self.accent, tint)
    }
}
