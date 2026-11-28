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
        provider: "agy",
        model: "gemini-3.8-flash-low",
        limit: if kind == Kind::Contextualize { 10 } else { 5 },
        document: None,
    };
    let mut explicit_model = false;
    let mut position = 0;
    while position < args.len() {
        let flag = args[position].as_str();
        let value = args
            .get(position + 1)
            .filter(|value| !value.starts_with("--") && !value.trim().is_empty())
            .ok_or_else(|| format!("Missing value for {flag}"))?;
        match flag {
            "--provider" => options.provider = value,
            "--model" => {
                options.model = value;
                explicit_model = true;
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
    if options.provider != "agy" && !explicit_model {
        return Err("--model is required with a hosted provider".into());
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
        let contextual = parse(&[], Kind::Contextualize).unwrap();
        assert_eq!(
            (contextual.provider, contextual.model, contextual.limit),
            ("agy", "gemini-3.8-flash-low", 10)
        );
        let openai = args(&["--provider", "openai", "--model", "gpt-6-luna"]);
        let chosen = parse(&openai, Kind::Contextualize).unwrap();
        assert_eq!((chosen.provider, chosen.model), ("openai", "gpt-6-luna"));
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
        assert!(parse(&args(&["--max-items", "2"]), Kind::Contextualize).is_err());
        assert!(parse(&args(&["--max-pages", "51"]), Kind::Contextualize).is_err());
    }
}
