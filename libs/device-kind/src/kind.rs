use crate::pictures;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DeviceKind {
    Headphones,
    Headset,
    Speaker,
    Microphone,
    UsbMicrophone,
    Webcam,
    Sound,
    Keyboard,
    Mouse,
    KeyboardAndMouse,
    GameController,
    Tablet,
    Input,
    Phone,
    Computer,
    Camera,
    Printer,
    Screen,
    MediaPlayer,
    Network,
    Wearable,
    Toy,
}

impl DeviceKind {
    pub fn picture(self) -> Option<&'static str> {
        match self {
            Self::Headphones => Some(pictures::HEADPHONES),
            Self::Headset => Some(pictures::HEADSET),
            Self::Speaker | Self::Sound => Some(pictures::SPEAKER),
            Self::Microphone => Some(pictures::MICROPHONE),
            Self::UsbMicrophone => Some(pictures::USB_MICROPHONE),
            Self::Webcam => Some(pictures::WEBCAM),
            Self::Screen => Some(pictures::SCREEN),
            Self::Keyboard | Self::KeyboardAndMouse => Some(pictures::KEYBOARD),
            Self::Mouse => Some(pictures::MOUSE),
            Self::GameController => Some(pictures::GAME_CONTROLLER),
            Self::Phone => Some(pictures::PHONE),
            Self::Tablet
            | Self::Input
            | Self::Computer
            | Self::Camera
            | Self::Printer
            | Self::MediaPlayer
            | Self::Network
            | Self::Wearable
            | Self::Toy => None,
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Self::Headphones => "Headphones",
            Self::Headset => "Headset",
            Self::Speaker => "Speaker",
            Self::Microphone => "Microphone",
            Self::UsbMicrophone => "USB microphone",
            Self::Webcam => "Webcam",
            Self::Sound => "Audio",
            Self::Keyboard => "Keyboard",
            Self::Mouse => "Mouse",
            Self::KeyboardAndMouse => "Keyboard and mouse",
            Self::GameController => "Game controller",
            Self::Tablet => "Tablet",
            Self::Input => "Input device",
            Self::Phone => "Phone",
            Self::Computer => "Computer",
            Self::Camera => "Camera",
            Self::Printer => "Printer",
            Self::Screen => "Display",
            Self::MediaPlayer => "Media player",
            Self::Network => "Network",
            Self::Wearable => "Wearable",
            Self::Toy => "Toy",
        }
    }

    pub(crate) fn is_exact(self) -> bool {
        !matches!(self, Self::Sound | Self::Input)
    }
}
