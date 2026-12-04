use crate::core::ports;

/// Dependencies needed by the waitlist use cases.
pub trait WaitlistEnv {
    type Repo: ports::WaitlistRepo;

    /// Repository that stores waitlist signups.
    fn waitlist_repo(&self) -> &Self::Repo;
}
