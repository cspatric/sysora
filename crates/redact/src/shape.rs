pub(crate) fn looks_secret(value: &[u8]) -> bool {
    let digit = value.iter().any(u8::is_ascii_digit);
    if digit {
        return true;
    }
    let upper = value.iter().any(u8::is_ascii_uppercase);
    let lower = value.iter().any(u8::is_ascii_lowercase);
    let other = value.iter().any(|byte| !byte.is_ascii_alphanumeric());
    let classes = usize::from(upper) + usize::from(lower) + usize::from(other);
    value.len() >= 20 && classes >= 2
}

#[cfg(test)]
mod tests {
    use super::looks_secret;

    #[test]
    fn digits_make_a_value_look_secret() {
        assert!(looks_secret(b"abcdefg1"));
    }

    #[test]
    fn plain_words_do_not() {
        assert!(!looks_secret(b"authentication"));
        assert!(!looks_secret(b"Authentication"));
    }

    #[test]
    fn long_mixed_values_without_digits_do() {
        assert!(looks_secret(b"abcdefghijKLMNOPQRSTuvwx"));
        assert!(!looks_secret(b"abcdefghijklmnopqrstuvwxyz"));
    }
}
