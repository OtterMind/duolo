use duolo_agent::Account;
use std::time::Duration;

/// Try the accounts after the exhausted one in order, skipping recently exhausted accounts.
pub(crate) fn next(
    accounts: &[Account],
    used: &str,
    exhausted_for: &dyn Fn(&Account) -> Option<Duration>,
) -> Option<Account> {
    let start = accounts.iter().position(|a| a.id() == used).unwrap_or(0);
    (1..accounts.len())
        .map(|i| &accounts[(start + i) % accounts.len()])
        .find(|a| exhausted_for(a).is_none_or(|elapsed| elapsed >= Duration::from_secs(3600)))
        .cloned()
}
