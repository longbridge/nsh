use super::DevRoute;

#[test]
fn only_android_emulator_tests_reach_host_loopback_directly() {
    let route = DevRoute::for_test("emulator-5580");
    assert_eq!(route, DevRoute::Emulator);
    assert_eq!(route.host(), "10.0.2.2");
    let xml = route.network_security_config();
    assert!(
        xml.contains(r#"<base-config cleartextTrafficPermitted="false" />"#),
        "{xml}"
    );
    assert!(
        xml.contains(r#"<domain-config cleartextTrafficPermitted="true">"#),
        "{xml}"
    );
    assert!(xml.contains("<domain>127.0.0.1</domain>"), "{xml}");
    assert!(xml.contains("<domain>10.0.2.2</domain>"), "{xml}");
    assert_eq!(xml.matches("<domain>").count(), 2, "{xml}");

    for serial in [
        "R5CR00000AA",
        "127.0.0.1:5555",
        "emulator-shop",
        "emulator-0",
        "emulator-+5580",
    ] {
        let route = DevRoute::for_test(serial);
        assert_eq!(route, DevRoute::Reverse, "{serial}");
        assert_eq!(route.host(), "127.0.0.1");
    }
}
