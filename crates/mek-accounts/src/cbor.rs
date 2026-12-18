//! The part of CBOR (RFC 8949) WebAuthn uses: an attestation object and a COSE key. Integers, byte and
//! text strings, arrays and maps, of definite length only; floats, tags, indefinite lengths and
//! anything else are refused. Input is a stranger's: nothing here panics or reads past its input, and
//! nesting and lengths are bounded.
#![deny(clippy::arithmetic_side_effects)]

/// How deep arrays and maps may nest. A COSE key in an attestation object is 3 deep.
const MAX_DEPTH: usize = 8;

/// A decoded item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    /// An integer, unsigned or negative, in the range CBOR allows.
    Int(i128),
    Bytes(Vec<u8>),
    Text(String),
    Array(Vec<Value>),
    /// Pairs in the order they came.
    Map(Vec<(Value, Value)>),
    Bool(bool),
    Null,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("not CBOR that WebAuthn sends")]
pub struct Malformed;

impl Value {
    /// The value under an integer key, in a map.
    pub fn int_key(&self, key: i128) -> Option<&Value> {
        self.find(|k| *k == Value::Int(key))
    }

    /// The value under a text key, in a map.
    pub fn text_key(&self, key: &str) -> Option<&Value> {
        self.find(|k| matches!(k, Value::Text(t) if t == key))
    }

    fn find(&self, is: impl Fn(&Value) -> bool) -> Option<&Value> {
        match self {
            Value::Map(pairs) => pairs.iter().find(|(k, _)| is(k)).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn as_int(&self) -> Option<i128> {
        match self {
            Value::Int(i) => Some(*i),
            _ => None,
        }
    }

    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            Value::Bytes(b) => Some(b),
            _ => None,
        }
    }

    pub fn as_text(&self) -> Option<&str> {
        match self {
            Value::Text(t) => Some(t),
            _ => None,
        }
    }
}

/// Decodes one item that is all of `bytes`.
pub fn decode(bytes: &[u8]) -> Result<Value, Malformed> {
    let (value, rest) = decode_prefix(bytes)?;
    if rest.is_empty() { Ok(value) } else { Err(Malformed) }
}

/// Decodes one item from the front of `bytes`, and answers what follows it.
pub fn decode_prefix(bytes: &[u8]) -> Result<(Value, &[u8]), Malformed> {
    let mut r = Reader { bytes, at: 0 };
    let value = r.item(0)?;
    Ok((value, bytes.get(r.at..).ok_or(Malformed)?))
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8], Malformed> {
        let end = self.at.checked_add(n).ok_or(Malformed)?;
        let slice = self.bytes.get(self.at..end).ok_or(Malformed)?;
        self.at = end;
        Ok(slice)
    }

    fn byte(&mut self) -> Result<u8, Malformed> {
        self.take(1)?.first().copied().ok_or(Malformed)
    }

    /// The argument of an item's head: its value, or its length.
    fn argument(&mut self, info: u8) -> Result<u64, Malformed> {
        let width = match info {
            0..=23 => return Ok(u64::from(info)),
            24 => 1,
            25 => 2,
            26 => 4,
            27 => 8,
            _ => return Err(Malformed),
        };
        Ok(self.take(width)?.iter().fold(0u64, |n, b| (n << 8) | u64::from(*b)))
    }

    /// A length, which can't be longer than what is left: each element takes a byte at least.
    fn length(&mut self, info: u8) -> Result<usize, Malformed> {
        let n = usize::try_from(self.argument(info)?).map_err(|_| Malformed)?;
        if n > self.bytes.len().saturating_sub(self.at) {
            return Err(Malformed);
        }
        Ok(n)
    }

    fn item(&mut self, depth: usize) -> Result<Value, Malformed> {
        if depth > MAX_DEPTH {
            return Err(Malformed);
        }
        let head = self.byte()?;
        let (major, info) = (head >> 5, head & 0x1f);
        match major {
            0 => Ok(Value::Int(i128::from(self.argument(info)?))),
            1 => Ok(Value::Int((-1i128).checked_sub(i128::from(self.argument(info)?)).ok_or(Malformed)?)),
            2 => {
                let n = self.length(info)?;
                Ok(Value::Bytes(self.take(n)?.to_vec()))
            }
            3 => {
                let n = self.length(info)?;
                Ok(Value::Text(std::str::from_utf8(self.take(n)?).map_err(|_| Malformed)?.to_owned()))
            }
            4 => {
                let n = self.length(info)?;
                let next = depth.checked_add(1).ok_or(Malformed)?;
                (0..n).map(|_| self.item(next)).collect::<Result<_, _>>().map(Value::Array)
            }
            5 => {
                let n = self.length(info)?;
                let next = depth.checked_add(1).ok_or(Malformed)?;
                let mut pairs = Vec::with_capacity(n);
                for _ in 0..n {
                    let key = self.item(next)?;
                    if pairs.iter().any(|(k, _)| *k == key) {
                        return Err(Malformed);
                    }
                    let value = self.item(next)?;
                    pairs.push((key, value));
                }
                Ok(Value::Map(pairs))
            }
            7 => match info {
                20 => Ok(Value::Bool(false)),
                21 => Ok(Value::Bool(true)),
                22 => Ok(Value::Null),
                _ => Err(Malformed),
            },
            _ => Err(Malformed),
        }
    }
}

/// The encoder the tests' software authenticator uses ([`crate::webauthn::soft`]).
#[cfg(any(test, feature = "conformance"))]
pub fn encode(v: &Value) -> Vec<u8> {
    fn head(out: &mut Vec<u8>, major: u8, n: u64) {
        let m = major << 5;
        match n {
            0..=23 => out.push(m | u8::try_from(n).expect("small")),
            24..=0xff => out.extend([m | 0x18, u8::try_from(n).expect("u8")]),
            0x100..=0xffff => {
                out.push(m | 0x19);
                out.extend(u16::try_from(n).expect("u16").to_be_bytes());
            }
            0x1_0000..=0xffff_ffff => {
                out.push(m | 0x1a);
                out.extend(u32::try_from(n).expect("u32").to_be_bytes());
            }
            _ => {
                out.push(m | 0x1b);
                out.extend(n.to_be_bytes());
            }
        }
    }
    fn go(out: &mut Vec<u8>, v: &Value) {
        let len = |n: usize| u64::try_from(n).expect("length");
        match v {
            Value::Int(i) if *i >= 0 => head(out, 0, u64::try_from(*i).expect("u64")),
            Value::Int(i) => head(out, 1, u64::try_from((-1i128).checked_sub(*i).expect("in range")).expect("u64")),
            Value::Bytes(b) => {
                head(out, 2, len(b.len()));
                out.extend(b);
            }
            Value::Text(t) => {
                head(out, 3, len(t.len()));
                out.extend(t.as_bytes());
            }
            Value::Array(items) => {
                head(out, 4, len(items.len()));
                for i in items {
                    go(out, i);
                }
            }
            Value::Map(pairs) => {
                head(out, 5, len(pairs.len()));
                for (k, v) in pairs {
                    go(out, k);
                    go(out, v);
                }
            }
            Value::Bool(b) => out.push(if *b { 0xf5 } else { 0xf4 }),
            Value::Null => out.push(0xf6),
        }
    }
    let mut out = Vec::new();
    go(&mut out, v);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        s.as_bytes().chunks(2).map(|pair| u8::from_str_radix(std::str::from_utf8(pair).expect("ascii"), 16).expect("hex")).collect()
    }

    #[test]
    fn rfc_8949_appendix_a() {
        for (bytes, want) in [
            ("00", Value::Int(0)),
            ("17", Value::Int(23)),
            ("1818", Value::Int(24)),
            ("1864", Value::Int(100)),
            ("1903e8", Value::Int(1000)),
            ("1b000000e8d4a51000", Value::Int(1_000_000_000_000)),
            ("1bffffffffffffffff", Value::Int(18_446_744_073_709_551_615)),
            ("3bffffffffffffffff", Value::Int(-18_446_744_073_709_551_616)),
            ("20", Value::Int(-1)),
            ("3863", Value::Int(-100)),
            ("4401020304", Value::Bytes(vec![1, 2, 3, 4])),
            ("6449455446", Value::Text("IETF".into())),
            ("62c3bc", Value::Text("\u{fc}".into())),
            ("f4", Value::Bool(false)),
            ("f6", Value::Null),
            ("83010203", Value::Array(vec![Value::Int(1), Value::Int(2), Value::Int(3)])),
            ("a201020304", Value::Map(vec![(Value::Int(1), Value::Int(2)), (Value::Int(3), Value::Int(4))])),
        ] {
            assert_eq!(decode(&hex(bytes)), Ok(want.clone()), "{bytes}");
            assert_eq!(encode(&want), hex(bytes), "{bytes}");
        }
    }

    #[test]
    fn what_webauthn_never_sends_is_refused() {
        for bytes in [
            "",                   // nothing
            "f97c00",             // a float
            "c11a514b67b0",       // a tag
            "5f42010243030405ff", // an indefinite byte string
            "9fff",               // an indefinite array
            "1c",                 // a reserved width
            "44010203",           // shorter than it says
            "0000",               // two items
            "a201020103",         // a repeated key
            "62c328",             // not UTF-8
            "9b7fffffffffffffff", // a length past the input
        ] {
            assert_eq!(decode(&hex(bytes)), Err(Malformed), "{bytes}");
        }
        let deep = format!("{}00", "81".repeat(MAX_DEPTH + 2));
        assert_eq!(decode(&hex(&deep)), Err(Malformed), "too deep");
    }

    #[test]
    fn any_bytes_decode_or_are_refused_without_a_panic() {
        // xorshift: the same bytes every run.
        let mut x = 0x2545_f491_4f6c_dd1du64;
        for _ in 0..20_000 {
            let mut bytes = Vec::new();
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let n = usize::try_from(x % 24).expect("small");
            for _ in 0..n {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                bytes.push(x.to_le_bytes()[0]);
            }
            let _ = decode(&bytes);
            if let Ok((_, rest)) = decode_prefix(&bytes) {
                assert!(rest.len() <= bytes.len());
            }
        }
    }
}
