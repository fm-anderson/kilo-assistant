use super::{LanguageModel, agy::Agy, groq::Groq, openai::OpenAi, openrouter::OpenRouter};
use std::collections::HashMap;
use std::io;

pub(crate) struct AnswerModels {
    pub primary: Box<dyn LanguageModel>,
    pub fallback: Option<Box<dyn LanguageModel>>,
    pub research: Option<Box<dyn LanguageModel>>,
}

#[derive(Clone, Copy)]
pub(super) enum Provider {
    Agy,
    Groq,
    OpenRouter,
    OpenAi,
}

impl Provider {
    pub(super) fn parse(name: &str) -> io::Result<Self> {
        match name {
            "agy" => Ok(Self::Agy),
            "groq" => Ok(Self::Groq),
            "openrouter" => Ok(Self::OpenRouter),
            "openai" => Ok(Self::OpenAi),
            _ => Err(invalid(
                "LLM_PROVIDER must be agy, groq, openrouter, or openai",
            )),
        }
    }

    pub(super) fn prefix(self) -> &'static str {
        match self {
            Self::Agy => "AGY",
            Self::Groq => "GROQ",
            Self::OpenRouter => "OPENROUTER",
            Self::OpenAi => "OPENAI",
        }
    }

    fn default_model(self) -> &'static str {
        match self {
            Self::Agy => "gemini-3.8-flash-low",
            Self::Groq => "openai/gpt-oss-120b",
            Self::OpenRouter => "baidu/ernie-5.5-flash-preview:free",
            Self::OpenAi => "gpt-6-luna",
        }
    }

    pub(super) fn create(
        self,
        key: Option<&str>,
        model: String,
    ) -> io::Result<Box<dyn LanguageModel>> {
        let required_key =
            || key.ok_or_else(|| invalid(&format!("{}_KEY is required", self.prefix())));
        match self {
            Self::Agy => Ok(Box::new(Agy::new(model))),
            Self::Groq => Ok(Box::new(Groq::new(required_key()?, model)?)),
            Self::OpenRouter => Ok(Box::new(OpenRouter::new(required_key()?, model)?)),
            Self::OpenAi => Ok(Box::new(OpenAi::new(required_key()?, model)?)),
        }
    }
}

pub(super) struct ModelConfig {
    pub(super) provider: Provider,
    pub(super) key: Option<String>,
    pub(super) primary: String,
    pub(super) fallback: Option<String>,
    pub(super) research: Option<String>,
}

impl ModelConfig {
    pub(super) fn load(get: impl Fn(&str) -> io::Result<Option<String>>) -> io::Result<Self> {
        let provider = Provider::parse(&get("LLM_PROVIDER")?.unwrap_or_else(|| "agy".to_string()))?;
        let prefix = provider.prefix();
        let primary = get(&format!("{prefix}_MODEL"))?
            .unwrap_or_else(|| provider.default_model().to_string());
        let fallback = get(&format!("{prefix}_MODEL_FALLBACK"))?.filter(|model| model != &primary);
        // Reuse the primary instance when research selects the same model.
        let research = get(&format!("{prefix}_MODEL_RESEARCH"))?.filter(|model| model != &primary);
        let key = match provider {
            Provider::Agy => None,
            _ => Some(
                get(&format!("{prefix}_KEY"))?
                    .ok_or_else(|| invalid(&format!("{prefix}_KEY is required")))?,
            ),
        };
        Ok(Self {
            provider,
            key,
            primary,
            fallback,
            research,
        })
    }

    fn create(&self, model: &str) -> io::Result<Box<dyn LanguageModel>> {
        self.provider.create(self.key.as_deref(), model.to_string())
    }

    fn primary_model(&self) -> io::Result<Box<dyn LanguageModel>> {
        let model = self.create(&self.primary)?;
        eprintln!(
            "Provider: {} | Model: {}",
            self.provider.prefix().to_ascii_lowercase(),
            self.primary
        );
        Ok(model)
    }
}

pub(crate) fn load_answer_models() -> io::Result<AnswerModels> {
    let values = read_dotenv()?;
    let config = ModelConfig::load(|name| setting(&values, name))?;
    let primary = config.primary_model()?;
    let fallback = config
        .fallback
        .as_deref()
        .map(|name| config.create(name))
        .transpose()?;
    let research = config
        .research
        .as_deref()
        .map(|name| config.create(name))
        .transpose()?;
    eprintln!(
        "Fallback model: {}",
        config.fallback.as_deref().unwrap_or("disabled")
    );
    eprintln!(
        "Research model: {}",
        config.research.as_deref().unwrap_or("primary")
    );
    eprintln!("Answer timeout: {}s", answer_timeout()?.as_secs());
    Ok(AnswerModels {
        primary,
        fallback,
        research,
    })
}

pub(crate) fn read_dotenv() -> io::Result<HashMap<String, String>> {
    let entries = match dotenvy::from_path_iter(".env") {
        Ok(entries) => entries,
        Err(dotenvy::Error::Io(error)) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(HashMap::new());
        }
        Err(_) => return Err(invalid("Could not read .env")),
    };

    entries
        .map(|entry| entry.map_err(|_| invalid("Invalid entry in .env")))
        .collect()
}

pub(crate) fn setting(values: &HashMap<String, String>, name: &str) -> io::Result<Option<String>> {
    let value = match std::env::var(name) {
        Ok(value) => Some(value),
        Err(std::env::VarError::NotPresent) => values.get(name).cloned(),
        Err(std::env::VarError::NotUnicode(_)) => {
            return Err(invalid(&format!("{name} is not valid Unicode")));
        }
    };

    match value {
        Some(value) if value.trim().is_empty() => Err(invalid(&format!("{name} cannot be empty"))),
        Some(value) => Ok(Some(value.trim().to_string())),
        None => Ok(None),
    }
}

pub(super) fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

pub(super) fn generation_key(name: &str) -> io::Result<String> {
    let values = read_dotenv()?;
    setting(&values, name)?.ok_or_else(|| invalid(&format!("{name} is required for ingestion")))
}

pub(crate) fn answer_timeout() -> io::Result<std::time::Duration> {
    let values = read_dotenv()?;
    let seconds = match setting(&values, "LLM_ANSWER_TIMEOUT_SECS")? {
        Some(value) => value
            .parse::<u64>()
            .ok()
            .filter(|seconds| *seconds > 0)
            .ok_or_else(|| invalid("LLM_ANSWER_TIMEOUT_SECS must be a positive integer"))?,
        None => 60,
    };
    Ok(std::time::Duration::from_secs(seconds))
}
