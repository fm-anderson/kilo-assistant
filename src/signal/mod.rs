mod activation;
mod feedback;
mod formatting;
mod mock_daemon;
mod protocol;
mod shutdown;
mod socket;

#[cfg(test)]
mod tests;

pub(crate) use activation::GroupActivation;
pub use mock_daemon::run_mock_daemon;
pub use protocol::parse_signal_notification;
pub(crate) use socket::run_socket_client;
