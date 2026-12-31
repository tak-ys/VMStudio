/// Transient display data. Never retain raw process output here.
#[derive(Clone, Default)]
pub struct Diagnostics {
    pub inventory: Option<CliDiagnostic>,
    pub operation: Option<CliDiagnostic>,
}

#[derive(Clone)]
pub struct CliDiagnostic {
    pub exit_code: Option<i32>,
    pub stderr: Excerpt,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Excerpt {
    Masked,
    MissingLibraries,
    NetworkSocketPathTooLong,
    Phrases(Vec<Option<&'static str>>),
}
