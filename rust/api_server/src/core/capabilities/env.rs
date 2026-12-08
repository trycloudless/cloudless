use crate::core::ports::capabilities::CapabilityProvider;

/// Access to the deployment's [`CapabilityProvider`].
///
/// Returns a trait object rather than an associated type: the provider is
/// picked at start-up (from `LIMITS_MODE`, or by a private binary that ships
/// its own implementation), so the concrete type is not known to this crate
/// and must not leak into every router, handler and middleware signature.
pub trait CapabilityEnv {
    /// The provider deciding what each account may do.
    fn capabilities(&self) -> &dyn CapabilityProvider;
}
