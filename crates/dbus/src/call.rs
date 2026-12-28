use crate::decode::valid_object_path;
use crate::encode::Encoder;
use crate::error::DbusError;
use crate::message::{Call, valid_bus_name, valid_dotted_name, valid_member};
use crate::policy::ensure_read_only;
use crate::signature::parse_signature;

pub const MAX_CALL_BODY_BYTES: usize = 8 * 1024;
const BUS_NAME: &str = "org.freedesktop.DBus";
const BUS_PATH: &str = "/org/freedesktop/DBus";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const MAX_ARGUMENT_BYTES: usize = 512;

fn invalid(what: &str) -> DbusError {
    DbusError::InvalidCall(what.to_owned())
}

fn argument(text: &str, what: &str) -> Result<(), DbusError> {
    if text.len() > MAX_ARGUMENT_BYTES || text.contains('\0') {
        return Err(invalid(what));
    }
    Ok(())
}

impl Call {
    pub fn new(
        destination: &str,
        path: &str,
        interface: &str,
        member: &str,
        signature: &str,
        body: Vec<u8>,
    ) -> Result<Self, DbusError> {
        if !valid_bus_name(destination) {
            return Err(invalid("the destination is not a bus name"));
        }
        if !valid_object_path(path) {
            return Err(invalid("the path is not an object path"));
        }
        if !valid_dotted_name(interface) {
            return Err(invalid("the interface is not a valid name"));
        }
        if !valid_member(member) {
            return Err(invalid("the member is not a valid name"));
        }
        ensure_read_only(interface, member)?;
        parse_signature(signature)?;
        if body.len() > MAX_CALL_BODY_BYTES {
            return Err(invalid("the body is larger than the limit"));
        }
        Ok(Self::unchecked(destination, path, interface, member, signature, body))
    }

    pub fn list_units() -> Self {
        Self::unchecked(
            "org.freedesktop.systemd1",
            "/org/freedesktop/systemd1",
            "org.freedesktop.systemd1.Manager",
            "ListUnits",
            "",
            Vec::new(),
        )
    }

    pub fn get_property(
        destination: &str,
        path: &str,
        interface: &str,
        property: &str,
    ) -> Result<Self, DbusError> {
        argument(interface, "the interface argument is too long")?;
        argument(property, "the property name is too long")?;
        let mut body = Encoder::new();
        body.string(interface)?;
        body.string(property)?;
        Self::new(destination, path, PROPERTIES, "Get", "ss", body.into_bytes())
    }

    pub fn get_all_properties(
        destination: &str,
        path: &str,
        interface: &str,
    ) -> Result<Self, DbusError> {
        argument(interface, "the interface argument is too long")?;
        let mut body = Encoder::new();
        body.string(interface)?;
        Self::new(destination, path, PROPERTIES, "GetAll", "s", body.into_bytes())
    }

    pub fn name_has_owner(name: &str) -> Result<Self, DbusError> {
        argument(name, "the name argument is too long")?;
        let mut body = Encoder::new();
        body.string(name)?;
        Self::new(BUS_NAME, BUS_PATH, BUS_NAME, "NameHasOwner", "s", body.into_bytes())
    }

    pub(crate) fn hello() -> Self {
        Self::unchecked(BUS_NAME, BUS_PATH, BUS_NAME, "Hello", "", Vec::new())
    }

    pub fn interface(&self) -> &str {
        &self.interface
    }

    pub fn member(&self) -> &str {
        &self.member
    }

    pub fn destination(&self) -> &str {
        &self.destination
    }

    pub fn path(&self) -> &str {
        &self.path
    }
}

#[cfg(test)]
mod tests {
    use crate::error::DbusError;
    use crate::message::Call;

    const SYSTEMD: &str = "org.freedesktop.systemd1";

    #[test]
    fn a_property_read_is_a_call_to_the_properties_interface() {
        let call = Call::get_property(
            SYSTEMD,
            "/org/freedesktop/systemd1/unit/ssh_2eservice",
            "org.freedesktop.systemd1.Service",
            "NRestarts",
        )
        .unwrap();
        assert_eq!(call.interface(), "org.freedesktop.DBus.Properties");
        assert_eq!(call.member(), "Get");
        assert_eq!(call.destination(), SYSTEMD);
        assert_eq!(call.path(), "/org/freedesktop/systemd1/unit/ssh_2eservice");
    }

    #[test]
    fn the_constructor_refuses_a_method_outside_the_list_before_anything_is_encoded() {
        for member in ["StartUnit", "StopUnit", "RestartUnit", "KillUnit"] {
            let result = Call::new(
                SYSTEMD,
                "/org/freedesktop/systemd1",
                "org.freedesktop.systemd1.Manager",
                member,
                "ss",
                Vec::new(),
            );
            assert!(matches!(result, Err(DbusError::MethodNotAllowed { .. })), "{member}");
        }
        let set = Call::new(
            SYSTEMD,
            "/org/freedesktop/systemd1",
            "org.freedesktop.DBus.Properties",
            "Set",
            "ssv",
            Vec::new(),
        );
        assert!(matches!(set, Err(DbusError::MethodNotAllowed { .. })));
    }

    #[test]
    fn names_paths_signatures_and_sizes_are_validated() {
        let list = |destination: &str, path: &str, member: &str, signature: &str, size: usize| {
            Call::new(
                destination,
                path,
                "org.freedesktop.systemd1.Manager",
                member,
                signature,
                vec![0; size],
            )
        };
        assert!(list(SYSTEMD, "/org/freedesktop/systemd1", "ListUnits", "", 0).is_ok());
        assert!(matches!(list("bad", "/x", "ListUnits", "", 0), Err(DbusError::InvalidCall(_))));
        assert!(matches!(
            list(SYSTEMD, "not/a/path", "ListUnits", "", 0),
            Err(DbusError::InvalidCall(_))
        ));
        assert!(matches!(list(SYSTEMD, "/x", "List Units", "", 0), Err(DbusError::InvalidCall(_))));
        assert!(list(SYSTEMD, "/x", "ListUnits", "((", 0).is_err());
        assert!(matches!(
            list(SYSTEMD, "/x", "ListUnits", "", 1 << 20),
            Err(DbusError::InvalidCall(_))
        ));
    }

    #[test]
    fn long_or_nul_arguments_are_refused() {
        assert!(Call::name_has_owner("org.freedesktop.systemd1").is_ok());
        assert!(Call::name_has_owner(&"a".repeat(1000)).is_err());
        assert!(Call::get_property(SYSTEMD, "/x", "org.x.I", "a\0b").is_err());
        assert!(Call::get_all_properties(SYSTEMD, "/x", &"i".repeat(1000)).is_err());
    }

    #[test]
    fn the_handshake_call_is_not_reachable_through_the_public_constructors() {
        let hello = Call::new(
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "Hello",
            "",
            Vec::new(),
        );
        assert!(matches!(hello, Err(DbusError::MethodNotAllowed { .. })));
        assert_eq!(Call::hello().member(), "Hello");
    }
}
