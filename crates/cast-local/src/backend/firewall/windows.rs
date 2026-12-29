//! What the firewall of Windows says of itself, which it tells every user.

use std::io;

use windows::Win32::NetworkManagement::WindowsFirewall::{
    INetFwPolicy2, NET_FW_PROFILE_TYPE2, NetFwPolicy2,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};

/// The kinds of networks for which Windows has rules of their own, by the
/// names it gives them, each with its bit.
const PROFILES: [(&str, i32); 3] = [("Domain", 1), ("Private", 2), ("Public", 4)];

/// Where in the registry the rules are.
const RULES: &str =
    r"SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy\FirewallRules";

/// The rules there are, and the kinds of the networks that this machine is on
/// and for which the firewall is turned on.
///
/// Must be called on a thread that uses nothing else of COM.
pub(super) fn in_force() -> io::Result<(Vec<String>, Vec<&'static str>)> {
    let key = windows_registry::LOCAL_MACHINE.open(RULES)?;
    let rules = key.values()?.filter_map(|(_, rule)| rule.try_into().ok());
    Ok((rules.collect(), profiles()?))
}

#[allow(unsafe_code, reason = "the firewall is asked through COM")]
fn profiles() -> windows::core::Result<Vec<&'static str>> {
    /// Lets go of COM on this thread.
    struct Initialized;
    impl Drop for Initialized {
        fn drop(&mut self) {
            // SAFETY: it was initialized on this thread, once for this.
            unsafe { CoUninitialize() }
        }
    }

    // SAFETY: nothing else is asked of this thread, and nothing is reserved.
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok()?;
    let _initialized = Initialized;
    // SAFETY: COM is initialized. What is made is let go of before it is not
    // any more, as it is declared later.
    let policy: INetFwPolicy2 =
        unsafe { CoCreateInstance(&NetFwPolicy2, None, CLSCTX_INPROC_SERVER) }?;
    // SAFETY: a call without arguments on an object that is there.
    let current = unsafe { policy.CurrentProfileTypes() }?;
    let mut profiles = Vec::new();
    for (name, bit) in PROFILES {
        if current & bit == 0 {
            continue;
        }
        // SAFETY: as above, with a profile that Windows knows.
        let is_on = unsafe { policy.get_FirewallEnabled(NET_FW_PROFILE_TYPE2(bit)) }?;
        if is_on.as_bool() {
            profiles.push(name);
        }
    }
    Ok(profiles)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_firewall_tells_any_user_what_is_in_force() {
        let asked = std::thread::spawn(in_force).join().unwrap();

        let (rules, _) = asked.unwrap();
        assert!(rules.iter().any(|rule| rule.contains("|Action=")));
    }
}
