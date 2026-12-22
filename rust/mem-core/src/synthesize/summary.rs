//! The summary a session leaves in a topic's list of sessions (`pipeline.py` `summary`).

/// The facts of one finished session that the summary keeps (`headless.parse`'s dict, as `summary` reads it).
#[derive(Debug, Clone, PartialEq)]
pub struct Session {
    pub role: String,
    pub model: String,
    /// USD per model family.
    pub costs: Vec<(String, f64)>,
    pub cost: f64,
    pub wall: f64,
    pub writes: usize,
    pub write_errors: usize,
    pub denied: usize,
    pub tool_errors: usize,
    pub has_result: bool,
    pub error: bool,
}

/// What `summary` keeps: the session without its stream facts, and whether it ended with a result and no error.
#[derive(Debug, Clone, PartialEq)]
pub struct Summary {
    pub role: String,
    pub model: String,
    pub costs: Vec<(String, f64)>,
    pub cost: f64,
    pub wall: f64,
    pub writes: usize,
    pub write_errors: usize,
    pub denied: usize,
    pub tool_errors: usize,
    pub ok: bool,
}

/// `summary(s)`.
#[must_use]
pub fn summary(s: &Session) -> Summary {
    Summary {
        role: s.role.clone(),
        model: s.model.clone(),
        costs: s.costs.clone(),
        cost: s.cost,
        wall: s.wall,
        writes: s.writes,
        write_errors: s.write_errors,
        denied: s.denied,
        tool_errors: s.tool_errors,
        ok: s.has_result && !s.error,
    }
}
