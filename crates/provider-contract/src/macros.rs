#[macro_export]
macro_rules! contract_tests {
    ($harness:expr) => {
        $crate::contract_tests!(
            @each $harness;
            chat_round_trip,
            tool_call_round_trip,
            streaming_text,
            streaming_tool_call,
            a_stream_that_the_endpoint_cuts_short_is_an_error,
            errors_map_to_the_closed_taxonomy,
            an_error_that_echoes_the_key_is_redacted,
            a_transient_failure_is_retried_and_audited,
            a_reply_that_is_not_what_the_vendor_documents_is_invalid,
            a_reply_that_is_too_large_is_refused,
            a_reply_that_never_ends_times_out,
            an_endpoint_that_is_not_there_is_reported_as_unreachable,
            health_and_discovery_report_what_was_measured,
            the_key_is_resolved_when_it_is_used,
            no_secret_reaches_any_output
        );
    };
    (@each $harness:expr; $($scenario:ident),+) => {
        $(
            #[test]
            fn $scenario() {
                $crate::suite::$scenario(&$harness);
            }
        )+
    };
}
