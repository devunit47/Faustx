use super::*;
use proptest::prelude::*;

proptest! {
    // 2f5d678: no unregistered OAuth prefix, including when a contact is configured.
    #[test]
    fn prop_user_agent_contacts_are_header_safe(
        contact in "[A-Za-z0-9@._-]{1,40}",
        forbidden in prop::sample::select(vec!['\r', '\n', '(', ')', '日']),
    ) {
        prop_assert!(FAUSTX_USER_AGENT.starts_with("Faustx/"));
        prop_assert_eq!(ggg_user_agent(&contact), Some(format!("{FAUSTX_USER_AGENT} (contact: {contact})")));
        let injected = format!("{contact}{forbidden}{contact}");
        prop_assert!(ggg_user_agent(&injected).is_none());
    }

    // 0332f62: lookalike hosts never receive GGG-specific transport behavior.
    #[test]
    fn prop_ggg_host_matching_is_exact(suffix in "[a-z]{1,20}", path in "[a-z/]{0,40}") {
        for host in ["www.pathofexile.com", "jp.pathofexile.com", "api.pathofexile.com", "web.poecdn.com"] {
            let url = format!("https://{host}/{path}");
            prop_assert!(is_ggg_url(&url));
            for fake in [format!("{host}.{suffix}"), format!("{host}@{suffix}.com"), format!("{suffix}{host}")] {
                let url = format!("https://{fake}/{path}");
                prop_assert!(!is_ggg_url(&url));
                prop_assert!(!is_official_dictionary_url(&url));
            }
        }
        // Use real dictionary routes so host checks cannot pass only because the
        // randomly generated path never names a dictionary endpoint.
        for host in ["www.pathofexile.com", "jp.pathofexile.com"] {
            for api in ["trade", "trade2"] {
                for endpoint in ["items", "stats", "static"] {
                    let path = format!("api/{api}/data/{endpoint}");
                    let url = format!("https://{host}/{path}");
                    prop_assert!(is_official_dictionary_url(&url));
                    for fake in [format!("{host}.{suffix}"), format!("{host}@{suffix}.com"), format!("{suffix}{host}")] {
                        let url = format!("https://{fake}/{path}");
                        prop_assert!(!is_official_dictionary_url(&url));
                    }
                }
            }
        }
    }
}
