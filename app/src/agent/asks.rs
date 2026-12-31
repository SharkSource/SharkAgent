//! Os pedidos do Claude Code e a resposta a cada um, no formato do Agent SDK: o que há para o
//! usuário ver antes de decidir e o que volta com a decisão dele.

use super::sessions::{DENIED, PLAN_DENIED, UNANSWERED};
use crate::protocol::{Always, Answer, Mode, PLAN, Place, QUESTIONS, Terms, keep_answers};
use serde_json::{Value, json};

/// O que mostrar do pedido. Em uma pasta sem confiança, uma regra gravada nela não valeria.
pub fn terms(details: &Value, trusted: bool) -> Terms {
    Terms {
        reason: reason(details),
        always: always(details, trusted),
    }
}

fn reason(details: &Value) -> String {
    let reason = details["decisionReason"].as_str().unwrap_or_default();
    match details["decisionReasonType"].as_str().unwrap_or_default() {
        "workingDir" => "Fica fora da pasta do projeto".to_owned(),
        // É o que o próprio cartão já diz.
        _ if reason.ends_with("requires approval") => String::new(),
        _ => reason.to_owned(),
    }
}

/// O que o Claude Code sugere aceitar de uma vez. Uma sugestão que a tela não saberia mostrar
/// por inteiro não é oferecida.
fn always(details: &Value, trusted: bool) -> Option<Always> {
    if details["suppressAlwaysAllowRule"] == true || details["autoModeUnchecked"] == true {
        return None;
    }
    let mut always = Always::default();
    let mut suggested = None;
    for update in details["suggestions"].as_array()? {
        match update["type"].as_str()? {
            "addRules" if update["behavior"] == "allow" => {
                suggested = suggested.or(serde_json::from_value(update["destination"].clone()).ok());
                for rule in update["rules"].as_array()? {
                    let tool = rule["toolName"].as_str()?;
                    always.rules.push(match rule["ruleContent"].as_str() {
                        Some(content) => format!("{tool}({content})"),
                        None => tool.to_owned(),
                    });
                }
            }
            "setMode" if update["mode"] == "acceptEdits" => always.edits = true,
            "addDirectories" => {
                let folders = update["directories"].as_array()?.iter();
                let folders: Option<Vec<_>> =
                    folders.map(|folder| folder.as_str().map(str::to_owned)).collect();
                always.folders.extend(folders?);
            }
            _ => return None,
        }
    }
    if always.edits && !always.rules.is_empty() {
        // A tela diria "nesta conversa" de uma regra que fica gravada.
        return None;
    }
    if !always.rules.is_empty() {
        let mut places = if trusted {
            vec![Place::Folder, Place::User, Place::Session]
        } else {
            vec![Place::Session, Place::User]
        };
        let first = suggested.and_then(|place| places.iter().position(|other| *other == place));
        if let Some(first) = first {
            let place = places.remove(first);
            places.insert(0, place);
        }
        always.places = places;
    }
    (always != Always::default()).then_some(always)
}

/// A decisão do usuário como um `PermissionResult`.
pub fn decision(answer: Answer, tool: &str, mut input: Value, details: &Value, terms: &Terms) -> Value {
    let updates = match &answer {
        Answer::Deny(note) => {
            return json!({ "behavior": "deny", "message": denial(tool, note.trim()) });
        }
        Answer::Answers(answers) => {
            keep_answers(&mut input, answers);
            Value::Null
        }
        Answer::Approve(mode) => {
            // Aprovar um plano nunca tira as perguntas de todo o resto.
            let mode = if *mode == Mode::AcceptEdits {
                *mode
            } else {
                Mode::Manual
            };
            json!([{ "type": "setMode", "mode": mode, "destination": "session" }])
        }
        Answer::Always(place) => match &terms.always {
            Some(always) => {
                let place = if always.places.contains(place) {
                    Some(*place)
                } else {
                    always.places.first().copied()
                };
                let mut updates = details["suggestions"].clone();
                for update in updates.as_array_mut().into_iter().flatten() {
                    // Pasta e modo valem só na conversa, como a tela diz.
                    let rules = update["type"] == "addRules";
                    let place = place.filter(|_| rules).unwrap_or(Place::Session);
                    update["destination"] = json!(place);
                }
                updates
            }
            None => Value::Null,
        },
        Answer::Allow => Value::Null,
    };
    let mut decision = json!({ "behavior": "allow", "updatedInput": input });
    if !updates.is_null() {
        decision["updatedPermissions"] = updates;
    }
    decision
}

/// O que o Claude lê quando o usuário diz não.
pub fn denial(tool: &str, note: &str) -> String {
    match (tool, note) {
        (QUESTIONS, _) => format!("{UNANSWERED} Siga com o que já sabe ou pergunte de outro modo."),
        (PLAN, "") => format!("{PLAN_DENIED} Pergunte o que mudar."),
        (PLAN, note) => format!("{PLAN_DENIED} O que ele pediu: {note}"),
        (_, "") => DENIED.to_owned(),
        (_, note) => format!("{DENIED} Em vez disso, ele pediu: {note}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(destination: &str) -> Value {
        json!({ "suggestions": [{
            "type": "addRules", "behavior": "allow", "destination": destination,
            "rules": [{ "toolName": "Bash", "ruleContent": "npm test *" }],
        }], "decisionReason": "This command requires approval", "decisionReasonType": "other" })
    }

    #[test]
    fn the_saved_rule_is_the_one_shown() {
        let details = rule("localSettings");
        let shown = terms(&details, true);
        assert_eq!(shown.reason, "");
        let always = shown.always.clone().unwrap();
        assert_eq!(always.rules, ["Bash(npm test *)"]);
        assert_eq!(always.places[0], Place::Folder);
        let input = json!({ "command": "npm test" });
        let save = |place| decision(Answer::Always(place), "Bash", input.clone(), &details, &shown);
        let user = save(Place::User);
        assert_eq!(user["updatedPermissions"][0]["destination"], "userSettings");
        assert_eq!(
            user["updatedPermissions"][0]["rules"],
            details["suggestions"][0]["rules"]
        );
        let once = decision(Answer::Allow, "Bash", input.clone(), &details, &shown);
        assert_eq!(once, json!({ "behavior": "allow", "updatedInput": input }));
    }

    #[test]
    fn an_untrusted_folder_never_receives_a_rule() {
        let details = rule("localSettings");
        let shown = terms(&details, false);
        assert_eq!(
            shown.always.as_ref().unwrap().places,
            [Place::Session, Place::User]
        );
        let saved = decision(Answer::Always(Place::Folder), "Bash", json!({}), &details, &shown);
        assert_eq!(saved["updatedPermissions"][0]["destination"], "session");
    }

    #[test]
    fn only_what_can_be_shown_is_offered() {
        let with = |update: Value| json!({ "suggestions": [update] });
        for hidden in [
            json!({}),
            json!({ "suggestions": [] }),
            with(json!({ "type": "setMode", "mode": "bypassPermissions" })),
            with(json!({ "type": "removeRules", "behavior": "deny", "rules": [] })),
            with(json!({ "type": "addRules", "behavior": "deny", "rules": [] })),
            json!({ "suggestions": rule("session")["suggestions"], "suppressAlwaysAllowRule": true }),
        ] {
            let shown = terms(&hidden, true);
            assert_eq!(shown.always, None, "{hidden}");
            let answer = decision(Answer::Always(Place::User), "Bash", json!({}), &hidden, &shown);
            assert!(answer["updatedPermissions"].is_null());
        }
        let outside = json!({ "decisionReasonType": "workingDir", "decisionReason": "Path is outside", "suggestions": [
            { "type": "setMode", "mode": "acceptEdits", "destination": "session" },
            { "type": "addDirectories", "directories": ["C:\\\\fora"], "destination": "userSettings" },
        ]});
        let shown = terms(&outside, true);
        let saved = decision(Answer::Always(Place::User), "Edit", json!({}), &outside, &shown);
        assert_eq!(
            saved["updatedPermissions"][1]["destination"], "session",
            "como a tela diz"
        );
        let always = shown.always.unwrap();
        assert!(always.edits && always.places.is_empty());
        assert_eq!(always.folders, ["C:\\\\fora"]);
        assert_eq!(shown.reason, "Fica fora da pasta do projeto");
    }

    #[test]
    fn a_plan_is_never_approved_without_questions_left() {
        let approve = |mode| {
            decision(
                Answer::Approve(mode),
                PLAN,
                json!({}),
                &Value::Null,
                &Terms::default(),
            )
        };
        for (mode, applied) in [
            (Mode::AcceptEdits, "acceptEdits"),
            (Mode::Manual, "default"),
            (Mode::Unasked, "default"),
        ] {
            assert_eq!(approve(mode)["updatedPermissions"][0]["mode"], applied);
        }
        let refused = decision(
            Answer::Deny(" menor ".into()),
            PLAN,
            json!({}),
            &Value::Null,
            &Terms::default(),
        );
        assert!(refused["message"].as_str().unwrap().ends_with("pediu: menor"));
    }
}
