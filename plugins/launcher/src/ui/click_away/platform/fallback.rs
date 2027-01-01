use qol_platform::PressedButton;

pub(crate) enum HitTest {}

impl HitTest {
    pub(crate) fn pointer_outside(&self, _pressed: Option<PressedButton>) -> bool {
        match *self {}
    }
}

pub(crate) fn hit_test(_window_title: &str) -> Option<HitTest> {
    None
}
