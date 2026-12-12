//! A steward's hand-over: the steward gives up on a pull request, and the owner is told,
//! whoever works on its branch.

use super::super::route::{Address, branch_address};
use super::super::*;

/// The reason of a hand-over.
pub(in crate::messaging) const HANDED_OVER: &str = "handed-over";

/// The address of a steward's notice with `reason`, sent `to`, where the reason decides it:
/// a hand-over goes to `owner` or `branch:<project>/<branch>` (meant for that branch, still
/// to the owner), and `owner` takes nothing but a hand-over. `None`: the ordinary address.
pub(in crate::messaging) fn address<'a>(reason: &str, to: &'a str) -> Result<Option<Address<'a>>> {
    let place = to.strip_prefix("branch:");
    match (reason == HANDED_OVER, to, place) {
        (true, OWNER, _) => Ok(Some(Address::HandOver(None))),
        (true, _, Some(place)) => Ok(Some(Address::HandOver(Some(branch_address(place)?)))),
        (true, _, None) => invalid(
            "a hand-over (--reason handed-over) goes to owner or branch:<project>/<branch>, not to a session, a role or a project",
        ),
        (false, OWNER, _) => {
            invalid("--to owner is for a steward's hand-over (--reason handed-over) only")
        }
        (false, _, _) => Ok(None),
    }
}

/// The line the owner gets with a hand-over meant for a branch.
pub(in crate::messaging) fn meant_for(project: &str, branch: &str) -> String {
    format!("Meant for: branch:{project}/{branch}; a steward's hand-over goes to the owner")
}

#[cfg(test)]
mod tests;
