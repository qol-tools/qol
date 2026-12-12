const TYPE_NONE: u32 = 1;
const TYPE_ID: u32 = 3;
const TYPE_INT: u32 = 4;
const TYPE_LONG: u32 = 5;
const TYPE_RECTANGLE: u32 = 10;
const TYPE_FRACTION: u32 = 11;
const TYPE_OBJECT: u32 = 15;
const TYPE_CHOICE: u32 = 19;
const HEADER: usize = 8;
const ALIGN: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ChoiceKind {
    Range = 1,
    Enum = 3,
    Flags = 4,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Value {
    Id(u32),
    Int(i32),
    Long(i64),
    Rectangle {
        width: u32,
        height: u32,
    },
    Fraction {
        num: u32,
        denom: u32,
    },
    Choice {
        kind: ChoiceKind,
        values: Vec<Value>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Prop {
    pub(super) key: u32,
    pub(super) flags: u32,
    pub(super) value: Value,
}

impl Prop {
    pub(super) fn new(key: u32, value: Value) -> Self {
        Self {
            key,
            flags: 0,
            value,
        }
    }

    pub(super) fn flagged(key: u32, flags: u32, value: Value) -> Self {
        Self { key, flags, value }
    }
}

impl Value {
    fn kind(&self) -> u32 {
        match self {
            Self::Id(_) => TYPE_ID,
            Self::Int(_) => TYPE_INT,
            Self::Long(_) => TYPE_LONG,
            Self::Rectangle { .. } => TYPE_RECTANGLE,
            Self::Fraction { .. } => TYPE_FRACTION,
            Self::Choice { .. } => TYPE_CHOICE,
        }
    }

    fn body(&self) -> Vec<u8> {
        match self {
            Self::Id(id) => id.to_ne_bytes().to_vec(),
            Self::Int(value) => value.to_ne_bytes().to_vec(),
            Self::Long(value) => value.to_ne_bytes().to_vec(),
            Self::Rectangle { width, height } => words(&[*width, *height]),
            Self::Fraction { num, denom } => words(&[*num, *denom]),
            Self::Choice { kind, values } => choice_body(*kind, values),
        }
    }

    fn write(&self, out: &mut Vec<u8>) {
        let body = self.body();
        out.extend_from_slice(&words(&[body.len() as u32, self.kind()]));
        out.extend_from_slice(&body);
        pad(out);
    }
}

fn choice_body(kind: ChoiceKind, values: &[Value]) -> Vec<u8> {
    let bodies: Vec<Vec<u8>> = values.iter().map(Value::body).collect();
    let (child_size, child_type) = match (values.first(), bodies.first()) {
        (Some(value), Some(body)) => (body.len() as u32, value.kind()),
        _ => (0, TYPE_NONE),
    };
    let mut out = words(&[kind as u32, 0, child_size, child_type]);
    for body in bodies {
        out.extend_from_slice(&body);
    }
    out
}

fn words(values: &[u32]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| value.to_ne_bytes())
        .collect()
}

fn pad(out: &mut Vec<u8>) {
    let padded = out.len().next_multiple_of(ALIGN);
    out.resize(padded, 0);
}

pub(super) fn object(object_type: u32, id: u32, props: &[Prop]) -> Vec<u8> {
    let mut body = words(&[object_type, id]);
    for prop in props {
        body.extend_from_slice(&words(&[prop.key, prop.flags]));
        prop.value.write(&mut body);
    }
    let mut out = words(&[body.len() as u32, TYPE_OBJECT]);
    out.extend_from_slice(&body);
    pad(&mut out);
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PropView<'a> {
    pub(super) flags: u32,
    kind: u32,
    body: &'a [u8],
}

impl PropView<'_> {
    pub(super) fn fraction(&self) -> Option<(u32, u32)> {
        match self.kind {
            TYPE_FRACTION => fraction_at(self.body, 0),
            TYPE_CHOICE => {
                let child_size = word_at(self.body, 8)?;
                let child_type = word_at(self.body, 12)?;
                if child_type != TYPE_FRACTION || child_size != 8 {
                    return None;
                }
                fraction_at(self.body, 16)
            }
            _ => None,
        }
    }
}

pub(super) fn find_prop(pod: &[u8], key: u32) -> Option<PropView<'_>> {
    let body = object_body(pod)?;
    let mut offset = HEADER;
    while offset + 2 * HEADER <= body.len() {
        let prop_key = word_at(body, offset)?;
        let flags = word_at(body, offset + 4)?;
        let size = word_at(body, offset + 8)? as usize;
        let kind = word_at(body, offset + 12)?;
        let start = offset + 2 * HEADER;
        let value = body.get(start..start.checked_add(size)?)?;
        if prop_key == key {
            return Some(PropView {
                flags,
                kind,
                body: value,
            });
        }
        offset = start + size.next_multiple_of(ALIGN);
    }
    None
}

fn object_body(pod: &[u8]) -> Option<&[u8]> {
    let size = word_at(pod, 0)? as usize;
    if word_at(pod, 4)? != TYPE_OBJECT {
        return None;
    }
    pod.get(HEADER..HEADER.checked_add(size)?)
}

fn word_at(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset.checked_add(4)?)?;
    Some(u32::from_ne_bytes(slice.try_into().ok()?))
}

fn fraction_at(bytes: &[u8], offset: usize) -> Option<(u32, u32)> {
    Some((word_at(bytes, offset)?, word_at(bytes, offset + 4)?))
}

pub(super) fn pod_len(pod: &[u8]) -> Option<usize> {
    word_at(pod, 0).map(|size| HEADER + size as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_encode_with_their_header_and_eight_byte_padding() {
        let cases = [
            (Value::Id(2), vec![4, TYPE_ID, 2, 0]),
            (Value::Int(-1), vec![4, TYPE_INT, u32::MAX, 0]),
            (
                Value::Long(0x0300_0000_0060_6014),
                vec![8, TYPE_LONG, 0x0060_6014, 0x0300_0000],
            ),
            (
                Value::Rectangle {
                    width: 2560,
                    height: 1440,
                },
                vec![8, TYPE_RECTANGLE, 2560, 1440],
            ),
            (
                Value::Fraction { num: 0, denom: 1 },
                vec![8, TYPE_FRACTION, 0, 1],
            ),
            (
                Value::Choice {
                    kind: ChoiceKind::Range,
                    values: vec![Value::Int(4), Value::Int(2), Value::Int(16)],
                },
                vec![28, TYPE_CHOICE, 1, 0, 4, TYPE_INT, 4, 2, 16, 0],
            ),
            (
                Value::Choice {
                    kind: ChoiceKind::Flags,
                    values: vec![Value::Int(8)],
                },
                vec![20, TYPE_CHOICE, 4, 0, 4, TYPE_INT, 8, 0],
            ),
            (
                Value::Choice {
                    kind: ChoiceKind::Enum,
                    values: Vec::new(),
                },
                vec![16, TYPE_CHOICE, 3, 0, 0, TYPE_NONE],
            ),
        ];
        for (value, expected) in cases {
            let mut out = Vec::new();
            value.write(&mut out);
            assert_eq!(out, words(&expected), "value: {value:?}");
            assert_eq!(out.len() % ALIGN, 0, "value: {value:?}");
        }
    }

    #[test]
    fn props_are_found_in_an_object_by_key() {
        let pod = object(
            0x40003,
            4,
            &[
                Prop::new(1, Value::Id(2)),
                Prop::flagged(0x20002, 0x18, Value::Long(7)),
                Prop::new(
                    0x20005,
                    Value::Choice {
                        kind: ChoiceKind::Range,
                        values: vec![
                            Value::Fraction { num: 30, denom: 1 },
                            Value::Fraction { num: 1, denom: 1 },
                            Value::Fraction { num: 60, denom: 1 },
                        ],
                    },
                ),
                Prop::new(0x20004, Value::Fraction { num: 0, denom: 1 }),
            ],
        );
        assert_eq!(pod_len(&pod), Some(pod.len()));
        assert_eq!(find_prop(&pod, 0x20002).map(|prop| prop.flags), Some(0x18));
        assert_eq!(find_prop(&pod, 1).map(|prop| prop.flags), Some(0));
        assert_eq!(
            find_prop(&pod, 0x20005).and_then(|prop| prop.fraction()),
            Some((30, 1))
        );
        assert_eq!(
            find_prop(&pod, 0x20004).and_then(|prop| prop.fraction()),
            Some((0, 1))
        );
        assert_eq!(find_prop(&pod, 1).and_then(|prop| prop.fraction()), None);
        assert_eq!(find_prop(&pod, 0x20003), None);
    }

    #[test]
    fn broken_pods_are_read_as_missing_never_out_of_bounds() {
        let pod = object(
            0x40003,
            4,
            &[Prop::new(0x20005, Value::Fraction { num: 30, denom: 1 })],
        );
        for cut in 0..pod.len() {
            let truncated = &pod[..cut];
            assert_eq!(find_prop(truncated, 0x20005), None, "cut at {cut}");
        }
        let mut not_object = pod.clone();
        not_object[4] = TYPE_CHOICE as u8;
        assert_eq!(find_prop(&not_object, 0x20005), None);
        let mut oversized = pod.clone();
        oversized[16 + 8..16 + 12].copy_from_slice(&u32::MAX.to_ne_bytes());
        assert_eq!(find_prop(&oversized, 0x20005), None);
        assert_eq!(find_prop(&[], 1), None);
    }
}
