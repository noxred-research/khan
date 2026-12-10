use khan::protocol::parse_json;
#[test]
fn bounded_json_uses_real_syntax_and_rejects_semantically_duplicate_keys() {
    let value = parse_json(
        br#"{"jsonrpc":"2.0","id":7,"params":{"name":"\u03bb","data":[true,null,3.5]}}"#,
        16,
        100,
    )
    .unwrap();
    assert_eq!(value["params"]["name"], "λ");
    for raw in [
        br#"{"id":1,"id":2}"#.as_slice(),
        br#"{"params":{"a":1,"\u0061":2}}"#,
        br#"{"x":NaN}"#,
        br#"{"x":Infinity}"#,
        br#"[1,]"#,
        br#"{"x":"\ud800"}"#,
        b"{} trailing",
    ] {
        assert!(parse_json(raw, 16, 100).is_err(), "{raw:?}");
    }
}
#[test]
fn json_limits_apply_to_actual_nested_values_and_tokens_without_relabeling_types() {
    assert!(parse_json(br#"{"a":[[1]]}"#, 2, 100).is_err());
    assert!(parse_json(br#"{"a":[[1]]}"#, 4, 100).is_ok());
    assert!(parse_json(br#"[0,0,0,0]"#, 16, 5).is_err());
    assert!(parse_json(&vec![b' '; 1_048_577], 16, 100).is_err());
    assert!(parse_json(b"{}", 0, 100).is_err());
    assert!(parse_json(b"{}", 16, 0).is_err());
}
