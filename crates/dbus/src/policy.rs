use crate::error::DbusError;

const READ_ONLY: [(&str, &str); 6] = [
    ("org.freedesktop.systemd1.Manager", "ListUnits"),
    ("org.freedesktop.DBus.Properties", "Get"),
    ("org.freedesktop.DBus.Properties", "GetAll"),
    ("org.freedesktop.DBus", "NameHasOwner"),
    ("org.freedesktop.DBus", "GetNameOwner"),
    ("org.freedesktop.DBus.Peer", "Ping"),
];

pub const fn read_only_methods() -> &'static [(&'static str, &'static str)] {
    &READ_ONLY
}

pub fn ensure_read_only(interface: &str, member: &str) -> Result<(), DbusError> {
    if READ_ONLY.iter().any(|(allowed_interface, allowed_member)| {
        *allowed_interface == interface && *allowed_member == member
    }) {
        Ok(())
    } else {
        Err(DbusError::MethodNotAllowed {
            interface: interface.chars().take(64).collect(),
            member: member.chars().take(64).collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{ensure_read_only, read_only_methods};
    use crate::error::DbusError;

    #[test]
    fn the_listed_methods_are_allowed() {
        for (interface, member) in read_only_methods() {
            assert!(ensure_read_only(interface, member).is_ok(), "{interface}.{member}");
        }
    }

    #[test]
    fn methods_that_change_state_are_refused() {
        for (interface, member) in [
            ("org.freedesktop.systemd1.Manager", "StartUnit"),
            ("org.freedesktop.systemd1.Manager", "StopUnit"),
            ("org.freedesktop.systemd1.Manager", "RestartUnit"),
            ("org.freedesktop.systemd1.Manager", "KillUnit"),
            ("org.freedesktop.systemd1.Manager", "Reload"),
            ("org.freedesktop.systemd1.Manager", "Reboot"),
            ("org.freedesktop.systemd1.Manager", "SetEnvironment"),
            ("org.freedesktop.systemd1.Manager", "Subscribe"),
            ("org.freedesktop.systemd1.Unit", "Restart"),
            ("org.freedesktop.DBus.Properties", "Set"),
            ("org.freedesktop.DBus", "RequestName"),
            ("org.freedesktop.DBus", "AddMatch"),
            ("org.freedesktop.DBus", "Hello"),
            ("", ""),
        ] {
            assert!(
                matches!(
                    ensure_read_only(interface, member),
                    Err(DbusError::MethodNotAllowed { .. })
                ),
                "{interface}.{member}"
            );
        }
    }

    #[test]
    fn the_match_is_exact_and_case_sensitive() {
        assert!(ensure_read_only("org.freedesktop.systemd1.Manager", "listunits").is_err());
        assert!(ensure_read_only("org.freedesktop.systemd1.manager", "ListUnits").is_err());
        assert!(ensure_read_only("org.freedesktop.systemd1.Manager", "ListUnits ").is_err());
        assert!(ensure_read_only("org.freedesktop.systemd1.Manager.", "ListUnits").is_err());
    }

    #[test]
    fn a_long_refused_name_is_cut_in_the_error() {
        let long = "x".repeat(10_000);
        let Err(DbusError::MethodNotAllowed { interface, member }) = ensure_read_only(&long, &long)
        else {
            panic!("not refused");
        };
        assert_eq!(interface.len(), 64);
        assert_eq!(member.len(), 64);
    }
}
