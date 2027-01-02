use std::path::Path;

const SAFE: &[u8] = b"-._~/!$&'()*+,=:@";

pub fn file_uri(path: &Path) -> String {
    let mut uri = String::from("file://");
    for &byte in path.as_os_str().as_encoded_bytes() {
        if byte.is_ascii_alphanumeric() || SAFE.contains(&byte) {
            uri.push(char::from(byte));
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri
}

pub fn file_uri_bytes(uri: &str) -> Option<Vec<u8>> {
    let encoded = uri.strip_prefix("file://")?.as_bytes();
    let mut bytes = Vec::with_capacity(encoded.len());
    let mut index = 0;
    while index < encoded.len() {
        let byte = encoded[index];
        let hex = encoded
            .get(index + 1..index + 3)
            .and_then(|pair| std::str::from_utf8(pair).ok())
            .and_then(|pair| u8::from_str_radix(pair, 16).ok());
        match (byte, hex) {
            (b'%', Some(decoded)) => {
                bytes.push(decoded);
                index += 3;
            }
            _ => {
                bytes.push(byte);
                index += 1;
            }
        }
    }
    bytes.starts_with(b"/").then_some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_uris_decode_percent_escapes_and_reject_other_schemes() {
        let cases: [(&str, Option<&[u8]>); 4] = [
            ("file:///tmp/a%2Fb%20c", Some(b"/tmp/a/b c")),
            ("file:///tmp/100%", Some(b"/tmp/100%")),
            ("file://host/x", None),
            ("trash:///x", None),
        ];
        for (uri, bytes) in cases {
            assert_eq!(file_uri_bytes(uri).as_deref(), bytes, "{uri}");
        }
    }

    #[test]
    fn a_path_survives_its_uri() {
        let path = "/a b/100% #1?.txt";
        let uri = file_uri(Path::new(path));
        assert_eq!(file_uri_bytes(&uri).as_deref(), Some(path.as_bytes()));
    }
}
