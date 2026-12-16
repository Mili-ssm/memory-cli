//! The loopback seam: compiled only with the `loopback-seam` feature (a test build, never a release). With
//! `MEM_TEST_FETCH_LOOPBACK=1` in the environment the guard accepts a loopback address on every hop, so an end-to-end
//! test can follow redirects between ports of one local server. Nothing else is relaxed: any other non-public address
//! is still refused.
//!
//! The variable is read here on every call, on purpose: this is test scaffolding behind a feature, not a production
//! input, and a feature-off build has neither this file nor the variable's name.

use std::net::IpAddr;

/// The variable that switches the seam on.
const VARIABLE: &str = "MEM_TEST_FETCH_LOOPBACK";

/// Whether the seam admits this address: loopback, with the variable set to `1`.
pub(super) fn admits(address: IpAddr) -> bool {
    address.is_loopback() && std::env::var(VARIABLE).is_ok_and(|value| value == "1")
}
