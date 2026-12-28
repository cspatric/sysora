use sysora_protocol::MAX_ID_LEN;

use crate::text::decode_component;

const MAX_CURSOR_BYTES: usize = 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Route {
    Fleet { after: Option<String> },
    Host { id: String },
    Incidents { host: Option<String>, open_only: bool, before: Option<String> },
    Incident { host: String, id: String },
    Unsupported,
    Health,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Miss {
    NotFound,
    BadRequest,
}

fn segment(raw: &str) -> Result<String, Miss> {
    let decoded = decode_component(raw).ok_or(Miss::BadRequest)?;
    if decoded.is_empty() || decoded.len() > MAX_ID_LEN {
        return Err(Miss::BadRequest);
    }
    Ok(decoded)
}

fn parameter<'a>(
    query: &'a [(String, String)],
    name: &str,
    max_bytes: usize,
) -> Result<Option<&'a str>, Miss> {
    let Some((_, value)) = query.iter().find(|(key, _)| key == name) else {
        return Ok(None);
    };
    if value.is_empty() {
        return Ok(None);
    }
    if value.len() > max_bytes {
        return Err(Miss::BadRequest);
    }
    Ok(Some(value))
}

pub(crate) fn parse(path: &str, query: &[(String, String)]) -> Result<Route, Miss> {
    let Some(rest) = path.strip_prefix('/') else {
        return Err(Miss::NotFound);
    };
    let segments: Vec<&str> = if rest.is_empty() { Vec::new() } else { rest.split('/').collect() };
    if segments.iter().any(|part| part.is_empty()) {
        return Err(Miss::NotFound);
    }
    match segments.as_slice() {
        [] => Ok(Route::Fleet { after: parameter(query, "after", MAX_ID_LEN)?.map(str::to_owned) }),
        ["healthz"] => Ok(Route::Health),
        ["unsupported"] => Ok(Route::Unsupported),
        ["hosts", id] => Ok(Route::Host { id: segment(id)? }),
        ["incidents"] => {
            let open_only = match parameter(query, "state", 8)? {
                None | Some("all") => false,
                Some("open") => true,
                Some(_) => return Err(Miss::BadRequest),
            };
            Ok(Route::Incidents {
                host: parameter(query, "host", MAX_ID_LEN)?.map(str::to_owned),
                open_only,
                before: parameter(query, "before", MAX_CURSOR_BYTES)?.map(str::to_owned),
            })
        }
        ["incidents", host, id] => Ok(Route::Incident { host: segment(host)?, id: segment(id)? }),
        _ => Err(Miss::NotFound),
    }
}

#[cfg(test)]
mod tests {
    use super::{Miss, Route, parse};

    fn query(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs.iter().map(|(key, value)| ((*key).to_owned(), (*value).to_owned())).collect()
    }

    #[test]
    fn the_known_routes_parse_and_decode_their_parts() {
        assert_eq!(parse("/", &[]), Ok(Route::Fleet { after: None }));
        assert_eq!(
            parse("/", &query(&[("after", "h_1")])),
            Ok(Route::Fleet { after: Some("h_1".to_owned()) })
        );
        assert_eq!(parse("/healthz", &[]), Ok(Route::Health));
        assert_eq!(parse("/unsupported", &[]), Ok(Route::Unsupported));
        assert_eq!(parse("/hosts/h%2F1", &[]), Ok(Route::Host { id: "h/1".to_owned() }));
        assert_eq!(
            parse("/incidents/h_1/memory%20x", &[]),
            Ok(Route::Incident { host: "h_1".to_owned(), id: "memory x".to_owned() })
        );
        assert_eq!(
            parse(
                "/incidents",
                &query(&[("state", "open"), ("host", "h_1"), ("before", "1.61.62")])
            ),
            Ok(Route::Incidents {
                host: Some("h_1".to_owned()),
                open_only: true,
                before: Some("1.61.62".to_owned())
            })
        );
        assert_eq!(
            parse("/incidents", &query(&[("state", "all"), ("unknown", "x")])),
            Ok(Route::Incidents { host: None, open_only: false, before: None })
        );
    }

    #[test]
    fn unknown_paths_and_odd_shapes_are_not_found() {
        for path in [
            "/index.html",
            "/hosts",
            "/hosts/",
            "/hosts/a/b",
            "/incidents/",
            "/incidents/a",
            "/incidents/a/b/c",
            "//",
            "/hosts//x",
            "/healthz/",
            "/static/console.css",
            "/favicon.ico",
            "/.git/config",
            "/hosts/../incidents",
        ] {
            assert_eq!(parse(path, &[]), Err(Miss::NotFound), "{path}");
        }
        assert_eq!(parse("hosts", &[]), Err(Miss::NotFound));
    }

    #[test]
    fn bad_encodings_lengths_and_states_are_bad_requests() {
        let long = "a".repeat(129);
        assert_eq!(parse("/hosts/%00", &[]), Err(Miss::BadRequest));
        assert_eq!(parse("/hosts/%zz", &[]), Err(Miss::BadRequest));
        assert_eq!(parse("/hosts/%ff", &[]), Err(Miss::BadRequest));
        assert_eq!(parse(&format!("/hosts/{long}"), &[]), Err(Miss::BadRequest));
        assert_eq!(parse("/incidents", &query(&[("state", "closed")])), Err(Miss::BadRequest));
        assert_eq!(parse("/", &query(&[("after", &long)])), Err(Miss::BadRequest));
        assert_eq!(
            parse("/incidents", &query(&[("before", &"1".repeat(1025))])),
            Err(Miss::BadRequest)
        );
        assert_eq!(parse("/incidents", &query(&[("host", &long)])), Err(Miss::BadRequest));
    }
}
