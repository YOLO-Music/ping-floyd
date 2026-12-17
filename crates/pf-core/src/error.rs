/// What can go wrong below the view models.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The socket could not be opened.
    #[error("could not connect: {0}")]
    Connect(String),
    /// An HTTP request got no answer.
    #[error("no answer: {0}")]
    Http(String),
}
