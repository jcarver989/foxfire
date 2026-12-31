#![cfg(all(feature = "host", not(target_arch = "wasm32")))]

use foxfire_blocks::session::{ConnectionHeader, ConnectionHeaderError};

#[test]
fn credentials_are_sensitive_and_not_shown_in_diagnostics() -> Result<(), ConnectionHeaderError> {
    let header: ConnectionHeader = "Authorization: Bearer example".parse()?;
    assert_eq!(header.name().as_str(), "authorization");
    assert_eq!(header.value(), "Bearer example");
    assert!(header.value().is_sensitive());
    assert!(!format!("{header:?}").contains("example"));
    Ok(())
}

#[test]
fn a_host_cannot_override_the_handshake_or_inject_a_second_header() {
    for name in ["Host", "Connection", "Upgrade", "Sec-WebSocket-Key", "Sec-WebSocket-Protocol"] {
        let header = format!("{name}: invalid");
        assert!(matches!(header.parse::<ConnectionHeader>(), Err(ConnectionHeaderError::ReservedName(_))));
    }
    assert!(matches!(
        "X-Token: value\r\nX-Header: injected".parse::<ConnectionHeader>(),
        Err(ConnectionHeaderError::InvalidValue)
    ));
}
