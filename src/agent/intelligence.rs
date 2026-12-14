use super::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Work {
    Question,
    Routine,
    Normal,
    Deep,
}

impl Work {
    pub(super) fn classify(prompt: &str) -> Self {
        let q = prompt.trim().to_ascii_lowercase();
        if q.len() > 400 || ["architect", "refactor", "debug", "migrat", "investigate", "implement", "optimize",
            "design", "across", "concurren", "race condition", "deadlock", "data loss", "data integrity", "corrupt",
            "intermittent", "security", "root cause", "prove ", "analyze", "distributed", "transaction", "regression"]
            .iter().any(|k| q.contains(k)) {
            return Self::Deep;
        }
        // A short answer-format instruction doesn't increase the difficulty of the question.
        let question = q.split_once('?').filter(|(_, suffix)| {
            let suffix = suffix.trim();
            !suffix.contains('?') && ["answer with ", "reply with ", "respond with "].iter().any(|p| suffix.starts_with(p))
        }).map_or(q.as_str(), |(question, _)| question);
        if q.len() < 140 && !q.contains(['\n', ';']) && !q.contains(" and ") {
            if ["rename ", "fix typo", "fix a typo", "fix the typo", "change the color", "update css", "format "]
                .iter().any(|p| q.starts_with(p)) {
                return Self::Routine;
            }
            if matches!(q.as_str(), "hi" | "hello" | "thanks" | "thank you") || (question.split_whitespace().count() <= 9
                && ["what is ", "what's ", "what does ", "who is ", "define ", "when was ", "how many "]
                    .iter().any(|p| q.starts_with(p))) {
                return Self::Question;
            }
        }
        Self::Normal
    }

    pub(super) fn guidance(self, prompt: &str) -> Option<&'static str> {
        let q = prompt.to_ascii_lowercase();
        if self == Self::Deep {
            return Some("Identify the constraint most likely to break the obvious solution. Test it against evidence before adding complexity. Prefer a counterexample over more speculation.");
        }
        if self == Self::Routine || (q.len() < 240 && q.starts_with("fix ")) {
            if q.contains(".py") {
                return Some("For a local Python fix use the existing code path. If testing directly, use the python tool with sys.dont_write_bytecode=True, load fresh code via runpy.run_path and put each assert on its own line. No extra files or duplicate runs.");
            }
            return Some("Prefer one local change and a focused behavior check. Expand only if evidence shows the fix needs it. No speculative helpers or dependencies.");
        }
        None
    }

    // Only opt known families in. Never persist an inferred setting, or override the user's choice.
    pub(super) fn effort(self, cfg: &Config) -> Option<&'static str> {
        if !cfg.adaptive_effort() || cfg.effort.is_some() || !supports_effort(cfg) {
            return None;
        }
        let model = cfg.model.rsplit('/').next()?.to_ascii_lowercase();
        let minimal = matches!(model.as_str(), "gpt-5" | "gpt-5-mini" | "gpt-5-nano" | "gpt-5-2025-08-07" | "gpt-5-mini-2025-08-07" | "gpt-5-nano-2025-08-07");
        let supported = match cfg.auth {
            Auth::OpenAI | Auth::ChatGpt => minimal || (!model.contains("chat") && !model.contains("pro") &&
                ["gpt-5.", "gpt-6.", "gpt-5-codex", "o3", "o4-mini"].iter().any(|p| model.starts_with(p))),
            Auth::Claude | Auth::Anthropic => ["claude-opus-4-5", "claude-opus-4-6", "claude-sonnet-4-6"].iter().any(|p| model.starts_with(p)),
            Auth::Google => false,
        };
        supported.then_some(match self {
            Self::Question if minimal => "minimal",
            Self::Question | Self::Routine => "low",
            Self::Normal => "medium",
            Self::Deep => "high",
        })
    }
}

#[derive(Default)]
pub(super) struct Router {
    pool: Vec<String>,
    latency: HashMap<String, f64>,
}
impl Router {
    pub(super) fn observe(&mut self, id: String, d: Duration) {
        let t = d.as_secs_f64().min(120.);
        self.latency
            .entry(id)
            .and_modify(|v| *v = 0.7 * *v + 0.3 * t)
            .or_insert(t);
    }
    fn choose(&self, prompt: &str, ctx: u64, models: &[ModelInfo]) -> Option<(String, bool)> {
        let hard = Work::classify(prompt) == Work::Deep;
        let needed = ctx.saturating_add(prompt.len() as u64 / 3 + 4096);
        let score = |i: usize, id: &str| {
            let (inp, _, out) = crate::api::input_rates(id);
            let cost = (inp * needed as f64 + out * 800.) / 1e6;
            let latency = self.latency.get(id).copied().unwrap_or(4.);
            let distance = if hard { self.pool.len() - 1 - i } else { i };
            distance as f64 * if hard { 16. } else { 2. } + cost * 30. + latency * 0.4
        };
        self.pool
            .iter()
            .enumerate()
            .filter(|(_, id)| {
                models
                    .iter()
                    .any(|m| &m.id == *id && m.ctx.unwrap_or(16384) >= needed)
            })
            .min_by(|(i, a), (j, b)| score(*i, a).total_cmp(&score(*j, b)))
            .map(|(_, m)| (m.clone(), hard))
    }
}
impl Agent {
    pub fn select_model(&mut self, m: String, emit: Emit) {
        self.router.pool.clear();
        self.set_model(m, emit);
    }

    pub(super) fn route_turn(&mut self, prompt: &str, emit: Emit) {
        if self.router.pool.is_empty() {
            return;
        }
        if let Some((id, hard)) = self.router.choose(
            prompt,
            self.stats.ctx.max(self.estimate_tokens()),
            &self.models,
        ) {
            if id != self.shown_model() {
                self.set_model(id.clone(), emit)
            }
            emit(Ev::Info(format!(
                "Route · {id} · {}",
                if hard { "complex task" } else { "routine task" }
            )))
        } else {
            emit(Ev::Info(
                "No route fits the context · retaining current model".into(),
            ))
        }
    }
    pub fn configure(&mut self, op: &str, arg: &str, emit: Emit) {
        if matches!(op, "pin" | "unpin" | "context" | "drop") {
            return self.inspect(op, arg, emit);
        }
        if op == "route" {
            let pool: Vec<_> = arg.split_whitespace().map(String::from).collect();
            if arg == "off" {
                self.router.pool.clear()
            } else if !arg.is_empty() {
                if pool.len() < 2
                    || pool.iter().any(|id| {
                        !self.models.iter().any(|m| &m.id == id) || self.owner(id) != self.current
                    })
                {
                    return emit(Ev::Error(
                        "Choose at least two exact /model IDs on this provider, fastest first"
                            .into(),
                    ));
                }
                self.router.pool = pool;
            }
            return emit(Ev::Info(format!(
                "Routing · {}",
                if self.router.pool.is_empty() {
                    "off · /route FAST STRONG".into()
                } else {
                    self.router.pool.join(" → ")
                }
            )));
        }
        let input = if op == "remember" {
            let Some((key, note)) = arg.split_once(' ') else {
                return emit(Ev::Error("Use /remember KEY NOTE".into()));
            };
            json!({"action":"save","key":key,"note":note})
        } else {
            json!({"action":"delete","key":arg})
        };
        match tools::memory(&input, &self.tctx) {
            Ok(s) => {
                self.system = build_system(&self.tctx.cwd, &scratch_dir(&self.dir));
                self.api.reset_thread();
                self.save_or_emit(emit);
                emit(Ev::Info(s))
            }
            Err(e) => emit(Ev::Error(e)),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn budget_keeps_risk_above_brevity() {
        assert_eq!(Work::classify("What is the capital of Peru? Answer with one word only."), Work::Question);
        assert_eq!(Work::classify("Fix intermittent data loss in db.py"), Work::Deep);
        assert!(Work::Normal.guidance("Fix totals.py").unwrap().contains("runpy"));
        assert!(Work::Question.guidance("What is Python?").is_none());
    }

    #[test]
    fn route_respects_window_and_difficulty() {
        let mut r = Router {
            pool: vec!["small".into(), "large".into()],
            ..Default::default()
        };
        let models = [
            ModelInfo {
                id: "small".into(),
                ctx: Some(8000),
            },
            ModelInfo {
                id: "large".into(),
                ctx: Some(64000),
            },
        ];
        assert_eq!(r.choose("hi", 0, &models).unwrap().0, "small");
        assert_eq!(r.choose("refactor", 0, &models).unwrap().0, "large");
        assert_eq!(r.choose("hi", 8000, &models).unwrap().0, "large");
        assert!(r.choose("hi", 65000, &models).is_none());
        r.observe("small".into(), Duration::from_secs(60));
        assert_eq!(r.choose("hi", 0, &models).unwrap().0, "large");
    }
}
