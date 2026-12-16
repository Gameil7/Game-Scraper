/// One step of the scraping workflow, in display order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Waiting,
    AccessingPage,
    ExtractingInfo,
    DownloadingScreenshots,
    SavingInfo,
    Completed,
}

impl Step {
    /// All steps in display order.
    pub const ALL: [Step; 6] = [
        Step::Waiting,
        Step::AccessingPage,
        Step::ExtractingInfo,
        Step::DownloadingScreenshots,
        Step::SavingInfo,
        Step::Completed,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Step::Waiting => "Waiting to scrape",
            Step::AccessingPage => "Accessing game page",
            Step::ExtractingInfo => "Extracting game information",
            Step::DownloadingScreenshots => "Downloading screenshots",
            Step::SavingInfo => "Saving game information",
            Step::Completed => "Completed",
        }
    }

    pub(super) fn index(self) -> usize {
        Step::ALL
            .iter()
            .position(|s| *s == self)
            .expect("every step is listed in Step::ALL")
    }
}

/// State of a single step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepState {
    Pending,
    Running,
    Completed,
    Failed,
    Skipped,
    Cancelled,
}
