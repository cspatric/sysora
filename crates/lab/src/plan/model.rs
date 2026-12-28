#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Host,
    Namespace,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Process {
    pub role: String,
    pub place: Place,
    pub unit: Option<Vec<String>>,
    pub args: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Run { place: Place, argv: Vec<String> },
    Lab { place: Place, args: Vec<String> },
    Start(Process),
    Stop(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entity {
    Role(String),
    Mount(String),
    Interface(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Plan {
    pub needs_network_namespace: bool,
    pub prepare: Vec<Step>,
    pub onset: Vec<Step>,
    pub end: Vec<Step>,
    pub entities: Vec<Entity>,
}
