use thiserror::Error;

/// Зонт-агрегатор ошибок ядра: собирает модульные ошибки через `#[from]`.
#[derive(Error, Debug, Clone)]
pub enum Error {
    #[error(transparent)]
    Snmp(#[from] crate::snmp::SnmpError),
    /// An SNMP scenario could not be planned, prepared, or executed.
    #[error(transparent)]
    SnmpScenario(#[from] crate::snmp::ScenarioError),
    /// An SNMP target, OID, or SET value could not be validated or encoded.
    #[error(transparent)]
    SnmpInput(#[from] crate::snmp::SnmpInputError),
    #[error(transparent)]
    Parse(#[from] crate::snmp::ParseError),
    #[error(transparent)]
    Scn(#[from] crate::scn::ScnError),
    /// A Potok SNMP agent log could not be annotated.
    #[error(transparent)]
    PotokLog(#[from] crate::potok_log::SnmpAgentLogError),
    /// An SNMP phase command could not be prepared or sent.
    #[error(transparent)]
    PhaseControl(#[from] crate::snmp::PhaseControlError),
    /// An SNMP phase cycle could not be prepared or executed.
    #[error(transparent)]
    PhaseCycle(#[from] crate::snmp::PhaseCycleError),
    #[error(transparent)]
    Task(#[from] crate::monitor::TaskError),
    #[error(transparent)]
    ScenarioBuild(#[from] crate::monitor::ScenarioBuildError),
    #[error(transparent)]
    ScenarioExecution(#[from] crate::monitor::ScenarioExecutionError),
    #[error(transparent)]
    MonitorCommand(#[from] crate::monitor::MonitorCommandError),
    /// A monitor setting was rejected during preparation.
    #[error(transparent)]
    MonitorConfig(#[from] crate::monitor::MonitorConfigError),
    #[error(transparent)]
    Monitor(#[from] crate::monitor::MonitorError),
    #[error(transparent)]
    PollingConfig(#[from] crate::polling::ConfigError),
    #[error(transparent)]
    ScenarioSpec(#[from] crate::monitor::ScenarioSpecError),
}
