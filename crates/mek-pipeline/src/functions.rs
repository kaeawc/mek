//! mek's functions: what a program can call, and with which options. What they do is the [`Host`](crate::Host)'s.

use serde_json::{Map, Value};

pub(crate) const PLAN: &str = "plan";

pub(crate) struct Function {
    pub(crate) name: &'static str,
    options: &'static [&'static str],
}

const fn function(name: &'static str, options: &'static [&'static str]) -> Function {
    Function { name, options }
}

/// docs/design.md, "What a pipeline can call". `plan` takes what ci-verdict does, which checks it.
pub(crate) const FUNCTIONS: &[Function] = &[
    function("dependencyPolicy", &["when"]),
    function("docs", &["when", "features"]),
    function("format", &["when", "files"]),
    function("lint", &["when", "features", "target"]),
    function("lockRules", &["when", "warn", "allowDuplicate", "second"]),
    function(PLAN, &["full", "nothing", "strict", "check"]),
    function("publicApi", &["when"]),
    function("release", &["when", "changelog"]),
    function("repoRules", &["when"]),
    function("script", &["when", "args"]),
    function("test", &["when", "features", "packages", "env"]),
    function("textLint", &["when"]),
    function("unusedDependencies", &["when"]),
];

/// A call whose form is right.
#[derive(Clone, Debug, PartialEq)]
pub struct Asked {
    pub function: &'static str,
    /// The file of a `script`.
    pub path: Option<String>,
    pub options: Map<String, Value>,
    /// Why the plan says that the change doesn't need it. `None`: do it.
    pub skip: Option<String>,
}

/// The start of a text that a program made, for a message about it.
pub(crate) fn short(text: &str) -> String {
    const MOST: usize = 300;
    let mut short: String = text.chars().take(MOST).collect();
    if short.len() < text.len() {
        short.push_str("...");
    }
    short
}

/// The error is for whoever wrote the program.
pub(crate) fn check(name: &str, arguments: Vec<Value>) -> Result<Asked, String> {
    let function = FUNCTIONS.iter().find(|f| f.name == name).ok_or_else(|| format!("{}: there is no such function", short(name)))?;
    let mut arguments = arguments.into_iter();
    let path = match (name, arguments.as_slice()) {
        ("script", [Value::String(path), ..]) => Some(path.clone()),
        ("script", _) => return Err("script: name a file of the repository".to_owned()),
        _ => None,
    };
    if path.is_some() {
        arguments.next();
    }
    let options = match (arguments.next(), arguments.next()) {
        (None, _) => Map::new(),
        (Some(Value::Object(options)), None) => options,
        _ => return Err(format!("{name}: takes one object of options")),
    };
    if let Some(option) = options.keys().find(|o| !function.options.contains(&o.as_str())) {
        return Err(format!("{name}: there is no option `{}`", short(option)));
    }
    let skip = match options.get("when") {
        None => None,
        // What `plan` gives for each check.
        Some(when) => match (when.get("run"), when.get("why")) {
            (Some(Value::Bool(true)), _) => None,
            (Some(Value::Bool(false)), why) => Some(why.and_then(Value::as_str).unwrap_or("The plan says no.").to_owned()),
            _ => return Err(format!("{name}: `when` takes a check of `plan`")),
        },
    };
    Ok(Asked { function: function.name, path, options, skip })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_call_has_one_right_form() {
        let check = |name, arguments: Value| check(name, serde_json::from_value(arguments).expect("an array"));
        assert_eq!(check("test", json!([])).map(|a| (a.function, a.skip)), Ok(("test", None)));
        assert_eq!(check("test", json!([{"when": {"run": true, "why": "x"}}])).map(|a| a.skip), Ok(None));
        assert_eq!(check("test", json!([{"when": {"run": false, "why": "only docs"}}])).map(|a| a.skip), Ok(Some("only docs".to_owned())));
        let script = check("script", json!(["a.sh", {"args": ["x"]}])).expect("a script");
        assert_eq!((script.path.as_deref(), &script.options["args"]), (Some("a.sh"), &json!(["x"])));
        for (name, arguments, why) in [
            ("tset", json!([]), "no such function"),
            ("test", json!([{"version": "1.0"}]), "no option `version`"),
            ("test", json!([{}, {}]), "one object"),
            ("test", json!(["a"]), "one object"),
            ("test", json!([null]), "one object"),
            ("test", json!([{"when": null}]), "a check of `plan`"),
            ("test", json!([{"when": true}]), "a check of `plan`"),
            ("test", json!([{"when": {"run": "yes"}}]), "a check of `plan`"),
            ("script", json!([]), "name a file"),
            ("script", json!([{"args": []}]), "name a file"),
            ("script", json!(["a.sh", "b.sh"]), "one object"),
            ("plan", json!([{"when": {"run": true}}]), "no option `when`"),
        ] {
            assert!(check(name, arguments.clone()).is_err_and(|e| e.contains(why)), "{name} {arguments}");
        }
    }
}
