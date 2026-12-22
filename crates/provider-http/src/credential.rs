use sysora_provider::{ErrorKind, ProviderError};
use sysora_secret::{Resolver, Secret, SecretRef};

pub fn resolve_secret(resolver: &Resolver, reference: &SecretRef) -> Result<Secret, ProviderError> {
    resolver
        .resolve(reference)
        .map_err(|error| ProviderError::new(ErrorKind::Credential, error.to_string()))
}

pub fn resolve_optional(
    resolver: &Resolver,
    reference: Option<&SecretRef>,
) -> Result<Option<Secret>, ProviderError> {
    reference.map(|reference| resolve_secret(resolver, reference)).transpose()
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use sysora_provider::ErrorKind;
    use sysora_secret::{Resolver, SecretRef};

    use super::{resolve_optional, resolve_secret};

    fn resolver() -> Resolver {
        Resolver::new(
            |name| (name == "PROVIDER_KEY").then(|| OsString::from("sk-credential-0123456789")),
            0,
        )
    }

    #[test]
    fn a_reference_is_resolved_when_asked() {
        let reference = SecretRef::parse("env:PROVIDER_KEY").unwrap();
        let secret = resolve_secret(&resolver(), &reference).unwrap();
        assert_eq!(secret.expose_text(), Some("sk-credential-0123456789"));
    }

    #[test]
    fn no_reference_means_no_credential() {
        assert!(resolve_optional(&resolver(), None).unwrap().is_none());
    }

    #[test]
    fn a_missing_variable_is_a_credential_error_that_names_the_variable() {
        let reference = SecretRef::parse("env:ABSENT_KEY").unwrap();
        let error = resolve_secret(&resolver(), &reference).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Credential);
        assert!(error.message().contains("ABSENT_KEY"), "{error}");
    }
}
