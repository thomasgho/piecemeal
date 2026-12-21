use std::fmt;

/// What went wrong, by what can be done about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// What was given cannot be used: a file, an argument, a name.
    Invalid,
    /// What was asked cannot be decided by the rules there are. Nothing is assumed.
    Unresolved,
    /// A ledger, or another record kept on disk, cannot be read or written, or does not hold
    /// what it should.
    Ledger,
    /// The kernel could not be run, or did not answer as the kernel does.
    Kernel,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    kind: Kind,
    message: String,
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub fn invalid(message: impl ToString) -> Self {
        Self::new(Kind::Invalid, message)
    }

    pub fn unresolved(message: impl ToString) -> Self {
        Self::new(Kind::Unresolved, message)
    }

    pub fn ledger(message: impl ToString) -> Self {
        Self::new(Kind::Ledger, message)
    }

    pub fn kernel(message: impl ToString) -> Self {
        Self::new(Kind::Kernel, message)
    }

    fn new(kind: Kind, message: impl ToString) -> Self {
        Self {
            kind,
            message: message.to_string(),
        }
    }

    pub fn kind(&self) -> Kind {
        self.kind
    }

    /// The same error, said of the file or the step it arose in.
    pub fn within(self, context: impl fmt::Display) -> Self {
        Self::new(self.kind, format!("{context}: {}", self.message))
    }
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

pub fn invalid<T>(message: impl ToString) -> Result<T> {
    Err(Error::invalid(message))
}

pub fn unresolved<T>(message: impl ToString) -> Result<T> {
    Err(Error::unresolved(message))
}

pub fn ledger<T>(message: impl ToString) -> Result<T> {
    Err(Error::ledger(message))
}

pub fn kernel<T>(message: impl ToString) -> Result<T> {
    Err(Error::kernel(message))
}
