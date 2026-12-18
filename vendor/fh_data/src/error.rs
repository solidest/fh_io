use core::fmt;

/// Lightweight, copyable error carrying a category and a source position.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Error {
    code: ErrorCode,
    pos: u32,
    aux: u32,
}

/// Error categories. `#[non_exhaustive]` allows future additions.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ErrorCode {
    // FhBin / decoding
    InvalidHeader,
    UnsupportedVersion,
    Truncated,
    UnexpectedEof,
    InvalidTag,
    InvalidVarint,
    LengthOverflow,
    LimitExceeded,
    DepthLimit,
    DuplicateKey,
    InvalidStructure,
    InvalidUtf8,
    // Numeric
    ParseIntOverflow,
    InvalidNumber,
    NumberOutOfRange,
    // Access / editing
    InvalidPath,
    NotFound,
    KeyNotFound,
    IndexOutOfBounds,
    TypeMismatch,
    KeyExists,
    InvalidOperation,
    // External format adapters
    UnsupportedType,
    UnsupportedValue,
    InvalidKeyType,
    ValueOutOfRange,
    InvalidSyntax,
}

impl ErrorCode {
    pub const fn name(self) -> &'static str {
        match self {
            ErrorCode::InvalidHeader => "InvalidHeader",
            ErrorCode::UnsupportedVersion => "UnsupportedVersion",
            ErrorCode::Truncated => "Truncated",
            ErrorCode::UnexpectedEof => "UnexpectedEof",
            ErrorCode::InvalidTag => "InvalidTag",
            ErrorCode::InvalidVarint => "InvalidVarint",
            ErrorCode::LengthOverflow => "LengthOverflow",
            ErrorCode::LimitExceeded => "LimitExceeded",
            ErrorCode::DepthLimit => "DepthLimit",
            ErrorCode::DuplicateKey => "DuplicateKey",
            ErrorCode::InvalidStructure => "InvalidStructure",
            ErrorCode::InvalidUtf8 => "InvalidUtf8",
            ErrorCode::ParseIntOverflow => "ParseIntOverflow",
            ErrorCode::InvalidNumber => "InvalidNumber",
            ErrorCode::NumberOutOfRange => "NumberOutOfRange",
            ErrorCode::InvalidPath => "InvalidPath",
            ErrorCode::NotFound => "NotFound",
            ErrorCode::KeyNotFound => "KeyNotFound",
            ErrorCode::IndexOutOfBounds => "IndexOutOfBounds",
            ErrorCode::TypeMismatch => "TypeMismatch",
            ErrorCode::KeyExists => "KeyExists",
            ErrorCode::InvalidOperation => "InvalidOperation",
            ErrorCode::UnsupportedType => "UnsupportedType",
            ErrorCode::UnsupportedValue => "UnsupportedValue",
            ErrorCode::InvalidKeyType => "InvalidKeyType",
            ErrorCode::ValueOutOfRange => "ValueOutOfRange",
            ErrorCode::InvalidSyntax => "InvalidSyntax",
        }
    }
}

const NO_POS: u32 = u32::MAX;

impl Error {
    /// Construct an error at a source position.
    pub const fn new(code: ErrorCode, pos: u32) -> Self {
        Error { code, pos, aux: 0 }
    }

    /// Construct an error without a meaningful source position.
    pub const fn simple(code: ErrorCode) -> Self {
        Error {
            code,
            pos: NO_POS,
            aux: 0,
        }
    }

    /// Construct an error with an auxiliary value (e.g. byte offset).
    pub const fn with_aux(code: ErrorCode, pos: u32, aux: u32) -> Self {
        Error { code, pos, aux }
    }

    /// Convenience constructor for decode errors.
    pub const fn decode(pos: u32) -> Self {
        Error::new(ErrorCode::InvalidStructure, pos)
    }

    pub const fn code(&self) -> ErrorCode {
        self.code
    }

    /// The source position, if one was recorded.
    pub const fn position(&self) -> Option<usize> {
        if self.pos == NO_POS {
            None
        } else {
            Some(self.pos as usize)
        }
    }

    /// Auxiliary value (e.g. offset/length information).
    pub const fn aux(&self) -> u32 {
        self.aux
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.code.name())?;
        if self.pos != NO_POS {
            write!(f, " at position {}", self.pos)?;
        }
        if self.aux != 0 {
            write!(f, " (aux {})", self.aux)?;
        }
        Ok(())
    }
}

impl std::error::Error for Error {}

pub type Result<T> = core::result::Result<T, Error>;
