//! How requests reach the user's server: its one or two addresses, the custom headers
//! an access proxy may need, and redirects that never take credentials elsewhere.
//!
//! Everything above keeps using the address the user signed in with. [`Client`] swaps
//! in the address in use when a request is sent, so saved downloads, queued changes
//! and cache keys don't change with the network.

mod client;
mod connection;
mod headers;
mod identity;
pub mod link;
pub mod presence;
mod store;
#[cfg(test)]
mod tests;

pub use client::{Client, NetError, RequestBuilder};
pub use connection::{Connection, ConnectionInfo};
pub use headers::{CustomHeader, HeaderProblem, check_name, check_value};
pub use identity::{AddressCheck, ServerProof};
pub use presence::Presence;
