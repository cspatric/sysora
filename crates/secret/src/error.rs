use std::io;
use std::path::PathBuf;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum ReferenceError {
    #[error("not a secret reference, write env:NAME, file:/absolute/path or credential:NAME")]
    NotAReference,
    #[error(
        "keyring: references are not supported, write env:NAME, file:/absolute/path or credential:NAME"
    )]
    KeyringUnsupported,
    #[error(
        "there is no reference that runs a command, write env:NAME, file:/absolute/path or credential:NAME"
    )]
    CommandUnsupported,
    #[error(
        "an env: reference needs a variable name of letters, digits and underscores that does not start with a digit"
    )]
    InvalidEnvironmentName,
    #[error("a file: reference needs an absolute path")]
    RelativePath,
    #[error(
        "a credential: reference needs a name of letters, digits, dots, dashes and underscores, with no slash"
    )]
    InvalidCredentialName,
    #[error("a secret reference is at most {limit} bytes long")]
    TooLong { limit: usize },
}

#[derive(Debug, Error)]
pub enum SecretError {
    #[error("the environment variable {name} is not set")]
    MissingEnvironment { name: String },
    #[error("the value of {reference} is empty")]
    Empty { reference: String },
    #[error(
        "the value of {reference} has a space or a control character, and a key has none; the value is not shown"
    )]
    InvalidCharacters { reference: String },
    #[error("the value of {reference} spans more than one line; the value is not shown")]
    MultipleLines { reference: String },
    #[error(
        "the credentials directory is not available: CREDENTIALS_DIRECTORY is not set to an absolute path"
    )]
    NoCredentialsDirectory,
    #[error("cannot open {}: {source}", path.display())]
    Open {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("{} is not a regular file", path.display())]
    NotAFile { path: PathBuf },
    #[error(
        "{} can be used by other users (mode {mode:04o}), run `chmod 600 {}` and try again",
        path.display(),
        path.display()
    )]
    TooPermissive { path: PathBuf, mode: u32 },
    #[error(
        "{} belongs to user {owner} and this process runs as user {expected}",
        path.display()
    )]
    WrongOwner { path: PathBuf, owner: u32, expected: u32 },
    #[error("{} is larger than {limit} bytes", path.display())]
    TooLarge { path: PathBuf, limit: usize },
    #[error("cannot write {}: {source}", path.display())]
    Write {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("{:?} is not a name that a stored secret can have", name)]
    InvalidName { name: String },
    #[error("cannot read the secret: {0}")]
    Read(#[source] io::Error),
    #[error("a secret is at most {limit} bytes long")]
    TooLongValue { limit: usize },
}

#[derive(Debug, Error)]
pub enum HardenError {
    #[error("cannot turn core dumps off: {0}")]
    CoreLimit(#[source] io::Error),
    #[error("cannot make the process undumpable: {0}")]
    Dumpable(#[source] io::Error),
}
