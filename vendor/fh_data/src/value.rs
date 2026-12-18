/// Temporary owned value used for edits and `take` operations.
#[derive(Clone, Debug)]
pub enum Value {
    Null,
    Bool(bool),
    Int(i64),
    Dec(f64),
    /// Text known to be valid UTF-8.
    Text(String),
    /// Text bytes (lazy UTF-8 validation; may contain arbitrary bytes).
    TextBytes(Vec<u8>),
    /// Arbitrary binary bytes.
    Bytes(Vec<u8>),
    Array(Vec<Value>),
    /// Ordered object members (keys are arbitrary bytes).
    Object(Vec<(Vec<u8>, Value)>),
}

impl Value {
    pub fn text(s: impl Into<String>) -> Value {
        Value::Text(s.into())
    }

    pub fn text_bytes(b: impl Into<Vec<u8>>) -> Value {
        Value::TextBytes(b.into())
    }

    pub fn bytes(b: impl Into<Vec<u8>>) -> Value {
        Value::Bytes(b.into())
    }

    pub fn array(v: Vec<Value>) -> Value {
        Value::Array(v)
    }

    pub fn object(v: Vec<(Vec<u8>, Value)>) -> Value {
        Value::Object(v)
    }

    pub fn type_tag(&self) -> crate::node::ValueTag {
        use crate::node::ValueTag;
        match self {
            Value::Null => ValueTag::Null,
            Value::Bool(_) => ValueTag::Bool,
            Value::Int(_) => ValueTag::Int,
            Value::Dec(_) => ValueTag::Dec,
            Value::Text(_) | Value::TextBytes(_) => ValueTag::Text,
            Value::Bytes(_) => ValueTag::Bin,
            Value::Array(_) => ValueTag::Array,
            Value::Object(_) => ValueTag::Object,
        }
    }
}

fn dec_eq(a: f64, b: f64) -> bool {
    a == b || (a.is_nan() && b.is_nan())
}

impl PartialEq for Value {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Value::Null, Value::Null) => true,
            (Value::Bool(a), Value::Bool(b)) => a == b,
            (Value::Int(a), Value::Int(b)) => a == b,
            (Value::Dec(a), Value::Dec(b)) => dec_eq(*a, *b),
            (Value::Text(a), Value::Text(b)) => a.as_bytes() == b.as_bytes(),
            (Value::Text(a), Value::TextBytes(b)) => a.as_bytes() == b.as_slice(),
            (Value::TextBytes(a), Value::Text(b)) => a.as_slice() == b.as_bytes(),
            (Value::TextBytes(a), Value::TextBytes(b)) => a == b,
            (Value::Bytes(a), Value::Bytes(b)) => a == b,
            (Value::Array(a), Value::Array(b)) => a == b,
            (Value::Object(a), Value::Object(b)) => a == b,
            _ => false,
        }
    }
}

impl From<()> for Value {
    fn from(_: ()) -> Self {
        Value::Null
    }
}

impl From<bool> for Value {
    fn from(v: bool) -> Self {
        Value::Bool(v)
    }
}

macro_rules! impl_from_int {
    ($($t:ty),*) => {
        $(impl From<$t> for Value {
            fn from(v: $t) -> Self {
                Value::Int(v as i64)
            }
        })*
    };
}
impl_from_int!(i8, i16, i32, i64, u8, u16, u32);

impl TryFrom<u64> for Value {
    type Error = crate::Error;

    fn try_from(v: u64) -> Result<Self, Self::Error> {
        i64::try_from(v)
            .map(Value::Int)
            .map_err(|_| crate::Error::simple(crate::ErrorCode::ParseIntOverflow))
    }
}

impl From<f64> for Value {
    fn from(v: f64) -> Self {
        Value::Dec(v)
    }
}

impl From<f32> for Value {
    fn from(v: f32) -> Self {
        Value::Dec(v as f64)
    }
}

impl From<&str> for Value {
    fn from(v: &str) -> Self {
        Value::Text(v.to_owned())
    }
}

impl From<String> for Value {
    fn from(v: String) -> Self {
        Value::Text(v)
    }
}

impl From<&[u8]> for Value {
    fn from(v: &[u8]) -> Self {
        Value::Bytes(v.to_vec())
    }
}

impl From<Vec<u8>> for Value {
    fn from(v: Vec<u8>) -> Self {
        Value::Bytes(v)
    }
}

impl From<Vec<Value>> for Value {
    fn from(v: Vec<Value>) -> Self {
        Value::Array(v)
    }
}
