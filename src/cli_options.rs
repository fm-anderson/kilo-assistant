//! Arguments shared by the legacy contextualization and navigation-summary commands.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Contextualize,
    Summarize,
}

pub struct GenerationOptions<'a> {
    pub provider: &'a str,
    pub model: &'a str,
    pub limit: usize,
    pub document: Option<&'a str>,
}

pub fn parse<'a>(args: &'a [String], kind: Kind) -> Result<GenerationOptions<'a>, String> {
    let mut options = GenerationOptions {
        provider: "",
        model: "",
        limit: if kind == Kind::Contextualize { 10 } else { 5 },
        document: None,
    };
    let mut position = 0;
    while position < args.len() {
        let flag = args[position].as_str();
        let value = args
            .get(position + 1)
            .filter(|value| !value.starts_with("--") && !value.trim().is_empty())
            .ok_or_else(|| format!("Missing value for {flag}"))?;
        match flag {
            "--provider" => {
                if !matches!(value.as_str(), "groq" | "openrouter" | "openai") {
                    return Err("--provider must be groq, openrouter, or openai".into());
                }
                options.provider = value;
            }
            "--model" => {
                options.model = value;
            }
            "--max-pages" if kind == Kind::Contextualize => {
                options.limit = bounded(value, 50, "--max-pages")?;
            }
            "--max-items" if kind == Kind::Summarize => {
                options.limit = bounded(value, 100, "--max-items")?;
            }
            "--document" if kind == Kind::Summarize => options.document = Some(value),
            other => return Err(format!("Unknown generation option: {other}")),
        }
        position += 2;
    }
    if options.provider.is_empty() {
        return Err("--provider is required".into());
    }
    if options.model.is_empty() {
        return Err("--model is required".into());
    }
    Ok(options)
}

fn bounded(value: &str, maximum: usize, flag: &str) -> Result<usize, String> {
    match value.parse::<usize>() {
        Ok(number) if (1..=maximum).contains(&number) => Ok(number),
        _ => Err(format!("{flag} must be between 1 and {maximum}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).into()).collect()
    }

    #[test]
    fn defaults_and_command_specific_options() {
        let openai = args(&["--provider", "openai", "--model", "gpt-6-luna"]);
        let chosen = parse(&openai, Kind::Contextualize).unwrap();
        assert_eq!(
            (chosen.provider, chosen.model, chosen.limit),
            ("openai", "gpt-6-luna", 10)
        );
        let arguments = args(&[
            "--provider",
            "groq",
            "--model",
            "chosen",
            "--max-items",
            "12",
            "--document",
            "manual.pdf",
        ]);
        let summaries = parse(&arguments, Kind::Summarize).unwrap();
        assert_eq!(
            (
                summaries.provider,
                summaries.model,
                summaries.limit,
                summaries.document
            ),
            ("groq", "chosen", 12, Some("manual.pdf"))
        );
    }

    #[test]
    fn rejects_missing_models_and_invalid_or_unrecognized_options() {
        for values in [
            vec![],
            vec!["--model", "chosen"],
            vec!["--provider", "unsupported-provider", "--model", "chosen"],
            vec!["--provider", "openrouter"],
            vec!["--provider", "openai"],
            vec!["--model", ""],
            vec!["--model", "--max-items"],
            vec!["--max-items", "0"],
            vec!["--max-items", "101"],
            vec!["--max-pages", "3"],
            vec!["--document"],
        ] {
            assert!(
                parse(&args(&values), Kind::Summarize).is_err(),
                "{values:?}"
            );
        }
        assert!(
            parse(
                &args(&[
                    "--provider",
                    "openai",
                    "--model",
                    "chosen",
                    "--max-items",
                    "2"
                ]),
                Kind::Contextualize
            )
            .is_err()
        );
        assert!(
            parse(
                &args(&[
                    "--provider",
                    "openai",
                    "--model",
                    "chosen",
                    "--max-pages",
                    "51"
                ]),
                Kind::Contextualize
            )
            .is_err()
        );
    }
}
