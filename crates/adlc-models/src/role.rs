//! Roles and model families (contract 7.4 and 12).

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Strength {
    Cheap,
    Mid,
    Frontier,
}

impl Strength {
    pub fn timeout(self) -> std::time::Duration {
        std::time::Duration::from_secs(match self {
            Self::Cheap => 60,
            Self::Mid => 180,
            Self::Frontier => 600,
        })
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        match text {
            "cheap" => Ok(Self::Cheap),
            "mid" => Ok(Self::Mid),
            "frontier" => Ok(Self::Frontier),
            _ => Err("Choose cheap, mid or frontier.".into()),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cheap => "cheap",
            Self::Mid => "mid",
            Self::Frontier => "frontier",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Role {
    Planner,
    Builder,
    Reviewer(String),
    Verifier,
    Fixer,
    Judge,
    SecondOpinion,
    /// The packet-only spec check of the `premortem` step.
    Premortem,
    /// The packet-only model approver of the human gate policy. It answers `approve` or
    /// `escalate`, and never shares the planner's model family.
    Approver,
    /// The read-only subagent that writes the architecture tour of a pull request. It
    /// reads the repository and writes no file.
    Tour,
    /// Process-owned eval role. Deliberately absent from `parse`.
    EvalOwner,
}

impl Role {
    pub fn parse(text: &str) -> Result<Self, String> {
        match text {
            "planner" => Ok(Self::Planner),
            "builder" => Ok(Self::Builder),
            "verifier" => Ok(Self::Verifier),
            "fixer" => Ok(Self::Fixer),
            "triage" | "judge" => Ok(Self::Judge),
            "second-opinion" => Ok(Self::SecondOpinion),
            "premortem" => Ok(Self::Premortem),
            "approver" => Ok(Self::Approver),
            "tour" => Ok(Self::Tour),
            _ => {
                if let Some(id) = text.strip_prefix("reviewer.")
                    && !id.is_empty()
                    && id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
                {
                    return Ok(Self::Reviewer(id.into()));
                }
                Err("Choose planner, builder, reviewer.<id>, verifier, fixer, triage, second-opinion, premortem, approver or tour.".into())
            }
        }
    }

    pub fn as_str(&self) -> String {
        match self {
            Self::Planner => "planner".into(),
            Self::Builder => "builder".into(),
            Self::Reviewer(id) => format!("reviewer.{id}"),
            Self::Verifier => "verifier".into(),
            Self::Fixer => "fixer".into(),
            Self::Judge => "triage".into(),
            Self::SecondOpinion => "second-opinion".into(),
            Self::Premortem => "premortem".into(),
            Self::Approver => "approver".into(),
            Self::Tour => "tour".into(),
            Self::EvalOwner => "eval-owner".into(),
        }
    }

    pub fn default_strength(&self) -> Strength {
        match self {
            Self::Planner | Self::SecondOpinion => Strength::Frontier,
            Self::Judge | Self::Premortem => Strength::Cheap,
            _ => Strength::Mid,
        }
    }

    pub fn reads_repo(&self) -> bool {
        matches!(
            self,
            Self::Planner | Self::Builder | Self::Verifier | Self::Fixer | Self::Tour
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelId(String);

impl ModelId {
    pub fn parse(text: &str) -> Result<Self, String> {
        if let Some((family, name)) = text.split_once('/')
            && !family.is_empty()
            && !name.is_empty()
            && !text.chars().any(|c| c.is_whitespace() || c.is_control())
        {
            return Ok(Self(text.into()));
        }
        Err("Use a model id with a family and name, such as acme/medium.".into())
    }

    pub fn family(&self) -> &str {
        self.0.split_once('/').expect("validated model id").0
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}
