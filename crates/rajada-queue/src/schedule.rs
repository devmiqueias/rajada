//! Agendador: inicia/para a fila em horários marcados e, se pedido, desliga o
//! computador quando tudo termina.
//!
//! A decisão (`tick`) é uma função pura, testada sem relógio real; `spawn_scheduler`
//! só a chama periodicamente e executa os comandos.

use std::sync::{Arc, RwLock};
use std::time::Duration;

use chrono::{Datelike, Days, Local, NaiveDateTime, NaiveTime, Weekday};
use serde::{Deserialize, Serialize};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::manager::Manager;

const TICK_INTERVAL: Duration = Duration::from_secs(15);
/// Se o PC ficou desligado/suspenso por dias, não "recupera" mais que isso.
const MAX_CATCH_UP_DAYS: u64 = 7;
pub const SHUTDOWN_GRACE_SECS: u32 = 60;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Schedule {
    pub start_at: Option<NaiveTime>,
    pub stop_at: Option<NaiveTime>,
    /// Dias em que o agendamento vale; vazio = todos os dias.
    pub weekdays: Vec<Weekday>,
    pub shutdown_when_done: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    StartQueue,
    StopQueue,
    ShutdownComputer,
}

/// Como a fila está agora.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct QueueActivity {
    /// Algo rodando ou esperando vaga.
    pub busy: bool,
    /// Algo ainda por terminar: rodando, esperando ou pausado.
    pub pending: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SchedulerState {
    pub last_tick: NaiveDateTime,
    /// A fila teve trabalho desde que o agendador começou (evita desligar à toa).
    pub saw_activity: bool,
    pub shutdown_requested: bool,
}

impl SchedulerState {
    pub fn new(now: NaiveDateTime) -> Self {
        Self {
            last_tick: now,
            saw_activity: false,
            shutdown_requested: false,
        }
    }
}

impl Schedule {
    fn runs_on(&self, day: Weekday) -> bool {
        self.weekdays.is_empty() || self.weekdays.contains(&day)
    }

    /// O horário `time` aconteceu em algum dia válido dentro de `(prev, now]`?
    fn crossed(&self, time: NaiveTime, prev: NaiveDateTime, now: NaiveDateTime) -> bool {
        if now <= prev {
            return false;
        }
        let earliest = now
            .date()
            .checked_sub_days(Days::new(MAX_CATCH_UP_DAYS))
            .unwrap_or(now.date());
        prev.date()
            .max(earliest)
            .iter_days()
            .take_while(|day| *day <= now.date())
            .any(|day| {
                let at = day.and_time(time);
                prev < at && at <= now && self.runs_on(day.weekday())
            })
    }
}

/// Decide o que fazer neste instante. Não muda nada: devolve o novo estado.
///
/// - Relógio que volta (fim do horário de verão, ajuste manual) não repete comandos:
///   o tempo de referência nunca anda para trás.
/// - Só desliga quando não sobra nada por terminar (pausados contam) e nunca no
///   mesmo instante em que a fila foi iniciada ou parada pelo horário.
/// - Se a fila voltar a trabalhar depois de um pedido de desligar (ex.: o usuário
///   cancelou com `shutdown /a`), um novo esvaziamento pode desligar de novo.
pub fn tick(
    schedule: &Schedule,
    state: SchedulerState,
    now: NaiveDateTime,
    queue: QueueActivity,
) -> (SchedulerState, Vec<Command>) {
    let now = now.max(state.last_tick);
    let mut commands = Vec::new();
    if schedule
        .start_at
        .is_some_and(|t| schedule.crossed(t, state.last_tick, now))
    {
        commands.push(Command::StartQueue);
    }
    if schedule
        .stop_at
        .is_some_and(|t| schedule.crossed(t, state.last_tick, now))
    {
        commands.push(Command::StopQueue);
    }
    let saw_activity = state.saw_activity || queue.busy;
    let already_requested = state.shutdown_requested && !queue.busy;
    let shutdown = schedule.shutdown_when_done
        && saw_activity
        && !queue.pending
        && !already_requested
        && commands.is_empty();
    if shutdown {
        commands.push(Command::ShutdownComputer);
    }
    let next = SchedulerState {
        last_tick: now,
        saw_activity,
        shutdown_requested: already_requested || shutdown,
    };
    (next, commands)
}

/// Roda o agendador em segundo plano até `stop`. Erros (ex.: falha ao desligar)
/// vão para `on_error`, para a interface mostrar.
pub fn spawn_scheduler(
    manager: Manager,
    schedule: Arc<RwLock<Schedule>>,
    stop: CancellationToken,
    on_error: impl Fn(String) + Send + 'static,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut state = SchedulerState::new(Local::now().naive_local());
        loop {
            tokio::select! {
                _ = stop.cancelled() => break,
                _ = tokio::time::sleep(TICK_INTERVAL) => {}
            }
            let current = schedule.read().unwrap_or_else(|p| p.into_inner()).clone();
            let activity = QueueActivity {
                busy: manager.is_busy(),
                pending: manager.has_pending(),
            };
            let (next, commands) = tick(&current, state, Local::now().naive_local(), activity);
            state = next;
            for command in commands {
                match command {
                    Command::StartQueue => manager.start_all(),
                    Command::StopQueue => manager.stop_all(),
                    Command::ShutdownComputer => {
                        if let Err(e) = shutdown_computer() {
                            on_error(format!("não consegui desligar o computador: {e}"));
                        }
                    }
                }
            }
        }
    })
}

/// Agenda o desligamento com prazo de 60 s (Windows: `shutdown /a` cancela; Linux: `shutdown -c`).
pub fn shutdown_computer() -> std::io::Result<()> {
    #[cfg(windows)]
    {
        // Caminho completo: não depende do PATH (que poderia apontar outro "shutdown").
        let system_root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
        let exe = std::path::Path::new(&system_root)
            .join("System32")
            .join("shutdown.exe");
        let status = std::process::Command::new(exe)
            .args(["/s", "/t", &SHUTDOWN_GRACE_SECS.to_string()])
            .args([
                "/c",
                "Rajada: downloads concluídos. Para cancelar, rode: shutdown /a",
            ])
            .status()?;
        if status.success() {
            Ok(())
        } else {
            Err(std::io::Error::other(format!(
                "o comando shutdown terminou com {status}"
            )))
        }
    }
    #[cfg(target_os = "linux")]
    {
        // `shutdown -h +1`: um minuto de prazo, cancelável com `shutdown -c`.
        // Caminho completo pelo mesmo motivo do Windows.
        let exe = ["/usr/sbin/shutdown", "/sbin/shutdown", "/usr/bin/shutdown"]
            .into_iter()
            .map(std::path::Path::new)
            .find(|p| p.exists())
            .ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "comando shutdown não encontrado",
                )
            })?;
        let status = std::process::Command::new(exe)
            .args([
                "-h",
                "+1",
                "Rajada: downloads concluídos. Para cancelar, rode: shutdown -c",
            ])
            .status()?;
        if status.success() {
            Ok(())
        } else {
            Err(std::io::Error::other(format!(
                "o comando shutdown terminou com {status}"
            )))
        }
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "desligar só é suportado no Windows e no Linux",
        ))
    }
}

#[cfg(test)]
mod tests {
    use chrono::NaiveDate;

    use super::*;

    fn at(day: u32, h: u32, m: u32) -> NaiveDateTime {
        // 2026-12-07 é uma segunda-feira.
        NaiveDate::from_ymd_opt(2026, 12, day)
            .unwrap()
            .and_hms_opt(h, m, 0)
            .unwrap()
    }

    fn time(h: u32, m: u32) -> NaiveTime {
        NaiveTime::from_hms_opt(h, m, 0).unwrap()
    }

    const IDLE: QueueActivity = QueueActivity {
        busy: false,
        pending: false,
    };
    const BUSY: QueueActivity = QueueActivity {
        busy: true,
        pending: true,
    };
    const ONLY_PAUSED: QueueActivity = QueueActivity {
        busy: false,
        pending: true,
    };

    fn shutdown_schedule() -> Schedule {
        Schedule {
            shutdown_when_done: true,
            ..Default::default()
        }
    }

    #[test]
    fn starts_once_when_the_hour_passes() {
        let schedule = Schedule {
            start_at: Some(time(2, 0)),
            ..Default::default()
        };
        let state = SchedulerState::new(at(7, 1, 59));

        let (state, first) = tick(&schedule, state, at(7, 2, 0), IDLE);
        let (_, second) = tick(&schedule, state, at(7, 2, 1), BUSY);

        assert_eq!(first, vec![Command::StartQueue]);
        assert!(second.is_empty(), "não repete no mesmo dia");
    }

    #[test]
    fn catches_up_across_midnight_after_sleep() {
        let schedule = Schedule {
            stop_at: Some(time(6, 0)),
            ..Default::default()
        };
        let (_, commands) = tick(
            &schedule,
            SchedulerState::new(at(7, 23, 0)),
            at(8, 7, 0),
            BUSY,
        );
        assert_eq!(commands, vec![Command::StopQueue]);
    }

    #[test]
    fn respects_weekday_filter() {
        let schedule = Schedule {
            start_at: Some(time(2, 0)),
            weekdays: vec![Weekday::Sat],
            ..Default::default()
        };
        let (_, monday) = tick(
            &schedule,
            SchedulerState::new(at(7, 1, 0)),
            at(7, 3, 0),
            IDLE,
        );
        let (_, saturday) = tick(
            &schedule,
            SchedulerState::new(at(12, 1, 0)),
            at(12, 3, 0),
            IDLE,
        );
        assert!(monday.is_empty());
        assert_eq!(saturday, vec![Command::StartQueue]);
    }

    #[test]
    fn clock_going_backwards_does_not_repeat_commands() {
        let schedule = Schedule {
            start_at: Some(time(1, 30)),
            ..Default::default()
        };
        let (state, first) = tick(
            &schedule,
            SchedulerState::new(at(7, 1, 0)),
            at(7, 1, 45),
            IDLE,
        );
        // Fim do horário de verão: o relógio volta para 01:10 e passa por 01:30 de novo.
        let (state, back) = tick(&schedule, state, at(7, 1, 10), BUSY);
        let (_, again) = tick(&schedule, state, at(7, 1, 35), BUSY);
        assert_eq!(first, vec![Command::StartQueue]);
        assert!(back.is_empty() && again.is_empty());
    }

    #[test]
    fn shuts_down_once_after_queue_drains() {
        let schedule = shutdown_schedule();
        let idle = SchedulerState::new(at(7, 10, 0));

        let (state, never_busy) = tick(&schedule, idle, at(7, 10, 1), IDLE);
        let (state, busy) = tick(&schedule, state, at(7, 10, 2), BUSY);
        let (state, drained) = tick(&schedule, state, at(7, 10, 3), IDLE);
        let (_, after) = tick(&schedule, state, at(7, 10, 4), IDLE);

        assert!(
            never_busy.is_empty(),
            "fila que nunca trabalhou não desliga o PC"
        );
        assert!(busy.is_empty());
        assert_eq!(drained, vec![Command::ShutdownComputer]);
        assert!(after.is_empty(), "pede para desligar uma vez só");
    }

    #[test]
    fn never_shuts_down_with_paused_downloads_left() {
        let schedule = shutdown_schedule();
        let (state, _) = tick(
            &schedule,
            SchedulerState::new(at(7, 10, 0)),
            at(7, 10, 1),
            BUSY,
        );
        let (_, commands) = tick(&schedule, state, at(7, 10, 2), ONLY_PAUSED);
        assert!(commands.is_empty());
    }

    #[test]
    fn stop_hour_does_not_trigger_shutdown_in_the_same_tick() {
        let schedule = Schedule {
            stop_at: Some(time(6, 0)),
            ..shutdown_schedule()
        };
        let (state, _) = tick(
            &schedule,
            SchedulerState::new(at(7, 5, 0)),
            at(7, 5, 59),
            BUSY,
        );
        let (_, commands) = tick(&schedule, state, at(7, 6, 0), IDLE);
        assert_eq!(commands, vec![Command::StopQueue]);
    }

    #[test]
    fn shutdown_can_fire_again_after_new_work() {
        let schedule = shutdown_schedule();
        let (state, _) = tick(
            &schedule,
            SchedulerState::new(at(7, 10, 0)),
            at(7, 10, 1),
            BUSY,
        );
        let (state, first) = tick(&schedule, state, at(7, 10, 2), IDLE);
        // Usuário cancelou com `shutdown /a` e colocou mais downloads.
        let (state, _) = tick(&schedule, state, at(7, 10, 3), BUSY);
        let (_, second) = tick(&schedule, state, at(7, 10, 4), IDLE);
        assert_eq!(first, vec![Command::ShutdownComputer]);
        assert_eq!(second, vec![Command::ShutdownComputer]);
    }

    #[test]
    fn disabled_shutdown_never_fires() {
        let schedule = Schedule::default();
        let (state, _) = tick(
            &schedule,
            SchedulerState::new(at(7, 10, 0)),
            at(7, 10, 1),
            BUSY,
        );
        let (_, commands) = tick(&schedule, state, at(7, 10, 2), IDLE);
        assert!(commands.is_empty());
    }
}
