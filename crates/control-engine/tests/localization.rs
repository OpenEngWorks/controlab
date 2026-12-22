use controlab_engine::localization::translate_result;
use serde_json::json;
#[test]
fn english_translation_protects_user_strings_and_numeric_results() {
    let input = json!({"title":"Resposta no Domínio do Tempo","details":{"stable":true},"source":"Resposta no Domínio do Tempo","path":"/tmp/Resposta no Domínio do Tempo","metrics":[{"label":"Estabilidade","value":"Estável"}]});
    let out = translate_result(input.clone(), "en").unwrap();
    assert_eq!(out["title"], "Time-Domain Response");
    assert_eq!(out["source"], input["source"]);
    assert_eq!(out["path"], input["path"]);
    assert_eq!(out["metrics"][0]["value"], "Estável");
    assert_eq!(translate_result(input.clone(), "pt-BR").unwrap(), input);
}

#[test]
fn time_plot_annotations_use_the_selected_decimal_separator() {
    use controlab_engine::time_response::analyze;
    let pt = analyze(&json!({"width": 720})).unwrap();
    let en = analyze(&json!({"width": 720, "language": "en"})).unwrap();
    assert_eq!(pt["details"]["step"], en["details"]["step"]);
    for (result, label) in [(&pt, "Mp 16,3%"), (&en, "Mp 16.3%")] {
        assert!(
            result["plots"]["step"]["svg"]
                .as_str()
                .unwrap()
                .contains(label)
        );
    }
}
