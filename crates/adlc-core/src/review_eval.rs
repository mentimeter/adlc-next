//! `adlc-next review-eval`: compare review with the base and head team rules
//! (contract §11.2, "Review eval"). The work is in [`adlc_review::eval`].

use adlc_review::eval::{self, Eval, Options};
use serde_json::Value;

/// The usage line of the verb.
pub const USAGE: &str =
    "Use review-eval --base REV [--head REV] [--trials N] [--max-cost USD] [--json].";

struct Args {
    base: String,
    head: String,
    options: Options,
    json: bool,
}

fn parse(args: &[String]) -> Result<Args, String> {
    let mut base = None;
    let mut head = "HEAD".to_string();
    let mut options = Options::default();
    let mut json = false;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let mut value = || {
            args.next()
                .filter(|v| !v.starts_with("--"))
                .cloned()
                .ok_or_else(|| format!("{arg} needs a value. {USAGE}"))
        };
        match arg.as_str() {
            "--base" => base = Some(value()?),
            "--head" => head = value()?,
            "--trials" => {
                options.trials = value()?
                    .parse()
                    .ok()
                    .filter(|n| (1..=10).contains(n))
                    .ok_or_else(|| format!("--trials takes a whole number from 1 to 10. {USAGE}"))?
            }
            "--max-cost" => {
                options.max_cost_usd = value()?
                    .parse()
                    .ok()
                    .filter(|n: &f64| n.is_finite() && *n >= 0.0)
                    .ok_or_else(|| format!("--max-cost takes US dollars, such as 2.00. {USAGE}"))?
            }
            "--json" => json = true,
            _ => return Err(format!("Unknown argument {arg}. {USAGE}")),
        }
    }
    let base = base.ok_or_else(|| format!("review-eval needs --base. {USAGE}"))?;
    Ok(Args {
        base,
        head,
        options,
        json,
    })
}

/// The models config of the base with every reviewer on the cheap strength.
/// The head never picks the eval's models.
fn cheap_config(base_config: Option<&str>) -> Result<adlc_models::ModelsConfig, String> {
    let mut root: Value = match base_config {
        Some(text) => serde_json::from_str(text)
            .map_err(|_| "The base .adlc/config.json is not JSON. Fix it on the base branch.")?,
        None => serde_json::json!({}),
    };
    let models = root
        .as_object_mut()
        .ok_or("The base .adlc/config.json is not an object. Fix it on the base branch.")?
        .entry("models")
        .or_insert_with(|| serde_json::json!({}));
    let roles = models
        .as_object_mut()
        .ok_or("The base models setting is not an object. Fix it on the base branch.")?
        .entry("roles")
        .or_insert_with(|| serde_json::json!({}));
    let roles = roles
        .as_object_mut()
        .ok_or("The base models.roles setting is not an object. Fix it on the base branch.")?;
    roles.retain(|name, _| !name.starts_with("reviewer"));
    roles.insert("reviewer".into(), Value::String("cheap".into()));
    adlc_models::ModelsConfig::from_config_json(Some(&root.to_string()))
        .map_err(|e| format!("{e} Fix models in the base .adlc/config.json."))
}

/// Usage errors return `Err`; eval results and failures print and return an exit code.
pub fn run(args: &[String]) -> Result<i32, String> {
    let args = parse(args)?;
    let result = (|| -> Result<eval::Report, String> {
        let cwd = std::env::current_dir()
            .map_err(|_| "Run from an existing repository folder.".to_string())?;
        let repo = crate::git::discover(&cwd).map_err(|e| format!("{} {}", e.message, e.next))?;
        let commit = |rev: &str| eval::commit(&repo.top, rev);
        let base = commit(&args.base)?;
        let head = commit(&args.head)?;
        let config = cheap_config(
            adlc_review::rules::base_text(&repo.top, &base, ".adlc/config.json")?.as_deref(),
        )?;
        let provider = adlc_models::GatewayProvider::from_env().ok();
        let work = repo.common_dir.join("adlc-next/review-eval");
        eval::run(&Eval {
            top: &repo.top,
            base: &base,
            head: &head,
            provider: provider.as_ref().map(|p| p as &dyn adlc_models::Provider),
            config: &config,
            work_dir: &work,
            options: args.options,
        })
    })();
    match result {
        Ok(report) => {
            if args.json {
                println!(
                    "{}",
                    serde_json::to_string(&report).expect("the report is JSON")
                );
            } else {
                print!("{}", report.markdown());
            }
            Ok(report.exit_code())
        }
        Err(message) => {
            eprintln!("adlc-next: review-eval stopped: {message}");
            Ok(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parse_needs_a_base_and_checks_values() {
        let parsed = parse(&args(&[
            "--base",
            "origin/main",
            "--trials",
            "2",
            "--max-cost",
            "0.5",
            "--json",
        ]))
        .unwrap();
        assert_eq!(
            (parsed.base.as_str(), parsed.head.as_str()),
            ("origin/main", "HEAD")
        );
        assert_eq!(parsed.options.trials, 2);
        assert_eq!(parsed.options.max_cost_usd, 0.5);
        assert!(parsed.json);
        for bad in [
            &[][..],
            &["--base"][..],
            &["--base", "a", "--trials", "0"][..],
            &["--base", "a", "--max-cost", "-1"][..],
            &["--base", "a", "extra"][..],
        ] {
            assert!(parse(&args(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_eval_config_puts_every_reviewer_on_cheap() {
        let config = cheap_config(Some(
            r#"{"models":{"roles":{"reviewer.security":{"strength":"frontier"},"builder":"mid"}}}"#,
        ))
        .unwrap();
        let reviewer =
            adlc_models::resolve(&config, &adlc_models::Role::Reviewer("security".into()));
        assert_eq!(reviewer.strength, Some(adlc_models::Strength::Cheap));
    }
}
