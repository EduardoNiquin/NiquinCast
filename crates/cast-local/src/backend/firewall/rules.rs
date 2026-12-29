//! The rules of the firewall of Windows, as it keeps them in the registry: a
//! line for each, such as
//! `v2.30|Action=Block|Active=TRUE|Dir=In|Protocol=17|Profile=Public|App=C:\a.exe|Name=a|`.
//!
//! When a program listens for the first time, Windows asks its user, and
//! writes such rules by the answer: for a user who is no administrator they
//! block, whatever they answered. A rule that blocks wins over one that
//! allows.

/// What stands for UDP.
const UDP: &str = "17";

/// Whether `rules` keep others from sending packets of UDP to `program` on
/// every network that this machine is on, whose kinds are `profiles`. On one of several it
/// is not blocked for good: Windows takes the networks that virtual machines
/// make up for public ones.
pub(super) fn block(rules: &[String], program: &str, profiles: &[&str]) -> bool {
    let is_blocked_on = |profile: &&str| rules.iter().any(|rule| blocks(rule, program, profile));
    !profiles.is_empty() && profiles.iter().all(is_blocked_on)
}

/// Whether `rule` alone does, on networks of `profile`.
fn blocks(rule: &str, program: &str, profile: &str) -> bool {
    let fields = || rule.split('|').filter_map(|field| field.split_once('='));
    let values = |name: &'static str| fields().filter(move |(n, _)| *n == name).map(|(_, v)| v);
    let is = |name, wanted: &str| values(name).any(|value| value.eq_ignore_ascii_case(wanted));
    // What a rule does not name, it is about all of.
    let is_or_any = |name, wanted| values(name).next().is_none() || is(name, wanted);

    let app = values("App").next();
    is("Action", "Block")
        && is("Active", "TRUE")
        && is("Dir", "In")
        && app.is_some_and(|app| app.to_lowercase() == program.to_lowercase())
        && is_or_any("Protocol", UDP)
        && is_or_any("Profile", profile)
        // One that is about some ports or peers says nothing of all.
        && ["LPort", "RPort", "RA4", "RA6"].iter().all(|name| values(name).next().is_none())
}

/// What an administrator types in PowerShell to let others reach `program` on
/// networks of `profiles`: the rules that Windows made for it go, and one that
/// allows takes their place.
pub(super) fn remedy(program: &str, profiles: &[&str]) -> String {
    // The one letter that means something between these quotes.
    let program = program.replace('\'', "''");
    let profiles = profiles.join(",");
    format!(
        "$p = '{program}'; \
         Get-NetFirewallApplicationFilter | Where-Object Program -eq $p | Get-NetFirewallRule | \
         Remove-NetFirewallRule; \
         New-NetFirewallRule -DisplayName NiquinCast -Direction Inbound -Action Allow \
         -Protocol UDP -Profile {profiles} -Program $p"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROGRAM: &str = r"C:\Users\Zoë\AppData\Local\Programs\NiquinCast\cast-host.exe";

    /// A rule as Windows writes it when its user has said no.
    fn rule(action: &str, protocol: u8, profile: &str) -> String {
        let program = PROGRAM.to_lowercase();
        format!(
            "v2.30|Action={action}|Active=TRUE|Dir=In|Protocol={protocol}|Profile={profile}|\
             App={program}|Name=NiquinCast host|Desc=NiquinCast host|Defer=User|"
        )
    }

    fn is_blocked(rules: &[String], profiles: &[&str]) -> bool {
        block(rules, PROGRAM, profiles)
    }

    #[test]
    fn a_program_is_blocked_whose_user_said_no_whatever_else_allows_it() {
        let rules = [
            rule("Allow", 17, "Private"),
            rule("Block", 6, "Private"),
            rule("Block", 17, "Private"),
        ];

        assert!(is_blocked(&rules, &["Private"]));
        assert!(!is_blocked(&rules[..2], &["Private"]));
        assert!(!is_blocked(&rules, &["Public"]));
        assert!(!is_blocked(&[], &["Private"]));
    }

    #[test]
    fn a_program_that_gets_through_on_one_of_the_networks_is_not_blocked() {
        let private = rule("Block", 17, "Private");
        let both = rule("Block", 17, "Private|Profile=Public");

        assert!(!is_blocked(&[private], &["Private", "Public"]));
        assert!(is_blocked(&[both], &["Private", "Public"]));
        // Without a network there is nothing to say.
        assert!(!is_blocked(&[rule("Block", 17, "Private")], &[]));
    }

    #[test]
    fn a_rule_about_something_else_blocks_nothing() {
        let block = rule("Block", 17, "Private");
        for (part, other) in [
            ("Active=TRUE", "Active=FALSE"),
            ("Dir=In", "Dir=Out"),
            ("cast-host", "cast-client"),
            ("Protocol=17", "Protocol=17|LPort=5000"),
        ] {
            let other = block.replace(part, other);
            assert_ne!(other, block);
            assert!(!is_blocked(&[other], &["Private"]));
        }
        // It is about every protocol and every network.
        let wide = block.replace("Protocol=17|Profile=Private|", "");
        assert!(is_blocked(&[wide], &["Private"]));
    }

    #[test]
    fn the_remedy_names_the_program_whatever_its_path_has_in_it() {
        let remedy = remedy(r"C:\Users\O'Hara\cast-host.exe", &["Private", "Public"]);

        assert!(remedy.starts_with(r"$p = 'C:\Users\O''Hara\cast-host.exe'; "));
        assert!(remedy.contains("-Profile Private,Public "), "{remedy}");
        assert!(!remedy.contains('\n'));
    }
}
