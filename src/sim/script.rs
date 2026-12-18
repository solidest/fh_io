//! Scripted input sequences (FR-07).

use crate::sample::Sample;

/// One script step: an optional virtual-clock activation time and a sample.
#[derive(Clone, Debug, PartialEq)]
pub struct ScriptStep {
    /// Virtual-clock time at which the step becomes available (`None` = next read).
    pub at_ns: Option<u64>,
    /// Sample value produced by this step.
    pub sample: Sample,
}

impl ScriptStep {
    /// Creates a step with no activation time (`None`).
    pub fn new(sample: impl Into<Sample>) -> Self {
        ScriptStep {
            at_ns: None,
            sample: sample.into(),
        }
    }

    /// Sets an activation time in nanoseconds.
    pub fn at(mut self, at_ns: u64) -> Self {
        self.at_ns = Some(at_ns);
        self
    }
}

/// Ordered sequence of scripted input samples.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Script {
    steps: Vec<ScriptStep>,
}

impl Script {
    /// Creates an empty script.
    pub fn new() -> Self {
        Script { steps: Vec::new() }
    }

    /// Creates a script from existing steps.
    pub fn from_steps(steps: Vec<ScriptStep>) -> Self {
        Script { steps }
    }

    /// Appends a step.
    pub fn step(mut self, step: ScriptStep) -> Self {
        self.steps.push(step);
        self
    }

    /// Borrows the steps.
    pub fn steps(&self) -> &[ScriptStep] {
        &self.steps
    }

    /// Number of steps.
    pub fn len(&self) -> usize {
        self.steps.len()
    }

    /// Returns true when the script has no steps.
    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::sample::SampleValue;

    #[test]
    fn script_builders() {
        let script = Script::new()
            .step(ScriptStep::new(SampleValue::Digital(true)))
            .step(ScriptStep::new(SampleValue::Digital(false)).at(10));
        assert_eq!(script.len(), 2);
        assert!(!script.is_empty());
        assert_eq!(script.steps()[1].at_ns, Some(10));
        assert!(Script::default().is_empty());
        assert_eq!(Script::from_steps(script.steps().to_vec()), script);
    }
}
