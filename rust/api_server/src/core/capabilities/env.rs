use crate::core::ports::capabilities::CapabilityProvider;

/// Access to the deployment's [`CapabilityProvider`].
pub trait CapabilityEnv {
    type Capabilities: CapabilityProvider;

    fn capabilities(&self) -> &Self::Capabilities;
}
