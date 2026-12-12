use std::mem::size_of;
use std::time::Duration;

use super::super::capture::{FrameLayout, MAX_FRAMES};
use super::ffi::{SpaMetaHeader, DATA_DMABUF, META_HEADER};
use super::pacing::{self, MAX_RATE};
use super::pod::{self, ChoiceKind, Prop, Value};

const OBJECT_FORMAT: u32 = 0x40003;
const OBJECT_BUFFERS: u32 = 0x40004;
const OBJECT_META: u32 = 0x40005;
const PARAM_ENUM_FORMAT: u32 = 3;
const PARAM_BUFFERS: u32 = 5;
const PARAM_META: u32 = 6;
const FORMAT_MEDIA_TYPE: u32 = 1;
const FORMAT_MEDIA_SUBTYPE: u32 = 2;
const FORMAT_VIDEO_FORMAT: u32 = 0x20001;
const FORMAT_VIDEO_MODIFIER: u32 = 0x20002;
const FORMAT_VIDEO_SIZE: u32 = 0x20003;
const FORMAT_VIDEO_FRAMERATE: u32 = 0x20004;
const FORMAT_VIDEO_MAX_FRAMERATE: u32 = 0x20005;
const MEDIA_TYPE_VIDEO: u32 = 2;
const MEDIA_SUBTYPE_RAW: u32 = 1;
const VIDEO_FORMAT_BGRX: u32 = 8;
const PROP_MANDATORY: u32 = 1 << 3;
const PROP_DONT_FIXATE: u32 = 1 << 4;
const BUFFERS_BUFFERS: u32 = 1;
const BUFFERS_BLOCKS: u32 = 2;
const BUFFERS_SIZE: u32 = 3;
const BUFFERS_STRIDE: u32 = 4;
const BUFFERS_DATA_TYPE: u32 = 6;
const META_TYPE: u32 = 1;
const META_SIZE: u32 = 2;
const PREFERRED_BUFFERS: i32 = 4;
const FEWEST_BUFFERS: i32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Modifier {
    Offered,
    Fixed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Reply {
    MemoryRefused,
    Fixate(Vec<Vec<u8>>),
    Settle {
        params: Vec<Vec<u8>>,
        interval: Duration,
    },
}

pub(super) fn enum_format(layout: &FrameLayout, modifier: Modifier) -> Vec<u8> {
    let modifier_value = layout.modifier as i64;
    let modifier_prop = match modifier {
        Modifier::Fixed => Prop::flagged(
            FORMAT_VIDEO_MODIFIER,
            PROP_MANDATORY,
            Value::Long(modifier_value),
        ),
        Modifier::Offered => Prop::flagged(
            FORMAT_VIDEO_MODIFIER,
            PROP_MANDATORY | PROP_DONT_FIXATE,
            Value::Choice {
                kind: ChoiceKind::Enum,
                values: vec![Value::Long(modifier_value), Value::Long(modifier_value)],
            },
        ),
    };
    pod::object(
        OBJECT_FORMAT,
        PARAM_ENUM_FORMAT,
        &[
            Prop::new(FORMAT_MEDIA_TYPE, Value::Id(MEDIA_TYPE_VIDEO)),
            Prop::new(FORMAT_MEDIA_SUBTYPE, Value::Id(MEDIA_SUBTYPE_RAW)),
            Prop::new(FORMAT_VIDEO_FORMAT, Value::Id(VIDEO_FORMAT_BGRX)),
            modifier_prop,
            Prop::new(
                FORMAT_VIDEO_SIZE,
                Value::Rectangle {
                    width: layout.width,
                    height: layout.height,
                },
            ),
            Prop::new(FORMAT_VIDEO_FRAMERATE, Value::Fraction { num: 0, denom: 1 }),
            Prop::new(
                FORMAT_VIDEO_MAX_FRAMERATE,
                Value::Choice {
                    kind: ChoiceKind::Range,
                    values: vec![
                        Value::Fraction {
                            num: MAX_RATE,
                            denom: 1,
                        },
                        Value::Fraction { num: 1, denom: 1 },
                        Value::Fraction {
                            num: MAX_RATE,
                            denom: 1,
                        },
                    ],
                },
            ),
        ],
    )
}

pub(super) fn buffers(layout: &FrameLayout) -> Vec<u8> {
    pod::object(
        OBJECT_BUFFERS,
        PARAM_BUFFERS,
        &[
            Prop::new(
                BUFFERS_BUFFERS,
                Value::Choice {
                    kind: ChoiceKind::Range,
                    values: vec![
                        Value::Int(PREFERRED_BUFFERS),
                        Value::Int(FEWEST_BUFFERS),
                        Value::Int(MAX_FRAMES as i32),
                    ],
                },
            ),
            Prop::new(BUFFERS_BLOCKS, Value::Int(1)),
            Prop::new(BUFFERS_SIZE, Value::Int(layout.size() as i32)),
            Prop::new(BUFFERS_STRIDE, Value::Int(layout.stride as i32)),
            Prop::new(
                BUFFERS_DATA_TYPE,
                Value::Choice {
                    kind: ChoiceKind::Flags,
                    values: vec![Value::Int(1 << DATA_DMABUF)],
                },
            ),
        ],
    )
}

pub(super) fn header_meta() -> Vec<u8> {
    pod::object(
        OBJECT_META,
        PARAM_META,
        &[
            Prop::new(META_TYPE, Value::Id(META_HEADER)),
            Prop::new(META_SIZE, Value::Int(size_of::<SpaMetaHeader>() as i32)),
        ],
    )
}

pub(super) fn reply_to_format(format: &[u8], layout: &FrameLayout) -> Reply {
    let Some(modifier) = pod::find_prop(format, FORMAT_VIDEO_MODIFIER) else {
        return Reply::MemoryRefused;
    };
    if modifier.flags & PROP_DONT_FIXATE != 0 {
        return Reply::Fixate(vec![
            enum_format(layout, Modifier::Fixed),
            enum_format(layout, Modifier::Offered),
        ]);
    }
    let max_framerate =
        pod::find_prop(format, FORMAT_VIDEO_MAX_FRAMERATE).and_then(|prop| prop.fraction());
    Reply::Settle {
        params: vec![buffers(layout), header_meta()],
        interval: pacing::frame_interval(max_framerate),
    }
}
