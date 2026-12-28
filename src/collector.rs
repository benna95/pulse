//! Legge il sistema tramite `sysinfo` e lo trasforma in [`Snapshot`].
//!
//! Il collector vive in un thread tutto suo, così un aggiornamento lento dei
//! processi non blocca mai la UI.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use sysinfo::{
    Disks, MINIMUM_CPU_UPDATE_INTERVAL, Networks, Pid, ProcessRefreshKind, ProcessesToUpdate,
    System, UpdateKind, Users,
};

use crate::event::{Command, Event};
use crate::model::{DiskStats, MemStats, NetStats, ProcInfo, Snapshot, SysInfo};

pub struct Collector {
    sys: System,
    networks: Networks,
    disks: Disks,
    users: Users,
    last_collect: Instant,
    process_kind: ProcessRefreshKind,
}

impl Collector {
    /// Crea il collector ed esegue una prima lettura.
    ///
    /// I valori di CPU e rete sono differenze, quindi diventano significativi solo
    /// dal secondo aggiornamento in poi. Il thread del collector attende
    /// [`MINIMUM_CPU_UPDATE_INTERVAL`] prima del primo vero snapshot.
    pub fn new() -> Result<Self, sysinfo::Error> {
        let mut sys = System::new()?;
        // Salta le voci dei singoli thread su Linux; elenchiamo solo i processi.
        let process_kind = ProcessRefreshKind::nothing()
            .with_cpu()
            .with_memory()
            .with_user(UpdateKind::OnlyIfNotSet)
            .without_tasks();
        sys.refresh_cpu_all();
        sys.refresh_memory();
        sys.refresh_processes_specifics(ProcessesToUpdate::All, true, process_kind);

        Ok(Self {
            sys,
            networks: Networks::new_with_refreshed_list()?,
            disks: Disks::new_with_refreshed_list()?,
            users: Users::new_with_refreshed_list()?,
            last_collect: Instant::now(),
            process_kind,
        })
    }

    pub fn collect(&mut self) -> Snapshot {
        let now = Instant::now();
        let secs = now
            .duration_since(self.last_collect)
            .as_secs_f64()
            .max(0.001);
        self.last_collect = now;

        self.sys.refresh_cpu_usage();
        self.sys.refresh_memory();
        self.sys
            .refresh_processes_specifics(ProcessesToUpdate::All, true, self.process_kind);
        self.networks.refresh(true);
        self.disks.refresh(true);

        let cores = self.sys.cpus();
        let core_count = cores.len().max(1) as f32;

        let mut nets: Vec<NetStats> = self
            .networks
            .iter()
            .map(|(name, data)| NetStats {
                name: name.to_string_lossy().into_owned(),
                // `received()` indica i "byte dall'ultimo aggiornamento", quindi si divide
                // per il tempo realmente trascorso, non per l'intervallo nominale.
                rx_rate: (data.received() as f64 / secs) as u64,
                tx_rate: (data.transmitted() as f64 / secs) as u64,
                rx_total: data.total_received(),
                tx_total: data.total_transmitted(),
            })
            .collect();
        nets.sort_by(|a, b| a.name.cmp(&b.name));

        let disks = self
            .disks
            .iter()
            .filter(|d| d.total_space() > 0)
            .map(|d| DiskStats {
                name: d.name().to_string_lossy().into_owned(),
                mount: d.mount_point().to_string_lossy().into_owned(),
                fs: d.file_system().to_string_lossy().into_owned(),
                kind: d.kind().to_string(),
                total: d.total_space(),
                available: d.available_space(),
            })
            .collect();

        let procs = self
            .sys
            .processes()
            .values()
            .map(|p| ProcInfo {
                pid: p.pid().as_u32(),
                name: p.name().to_string_lossy().into_owned(),
                cpu: p.cpu_usage() / core_count,
                mem: p.memory(),
                status: format!("{:?}", p.status()),
                user: p
                    .user_id()
                    .and_then(|uid| self.users.get_user_by_id(uid))
                    .map(|u| u.name().to_owned())
                    .unwrap_or_default(),
            })
            .collect();

        let load = System::load_average().map(|l| [l.one, l.five, l.fifteen]);

        Snapshot {
            sys: SysInfo {
                hostname: System::host_name().unwrap_or_default(),
                os: System::long_os_version()
                    .or_else(|_| System::name())
                    .unwrap_or_default(),
                uptime_secs: System::uptime().unwrap_or_default(),
                load: load.unwrap_or_default(),
            },
            cpu_brand: cores
                .first()
                .map(|c| c.brand().to_owned())
                .unwrap_or_default(),
            cpu_total: self.sys.global_cpu_usage(),
            cpu_cores: cores.iter().map(|c| c.usage()).collect(),
            mem: MemStats {
                total: self.sys.total_memory(),
                used: self.sys.used_memory(),
                swap_total: self.sys.total_swap(),
                swap_used: self.sys.used_swap(),
            },
            nets,
            disks,
            procs,
        }
    }

    /// Invia un segnale di kill e descrive l'esito per il footer.
    pub fn kill(&self, pid: u32) -> String {
        // std::process::id() restituisce PID del programma in esecuzione, 
        // quindi non posso uccidere me stesso
        if pid <= 1 || pid == std::process::id() {
            return format!("Refusing to kill PID {pid}");
        }
        // il metodo process mi restituisce un Option<&Process>, 
        // quindi se il processo non esiste più, restituisco un messaggio di errore
        match self.sys.process(Pid::from_u32(pid)) {
            Some(p) => {
                let name = p.name().to_string_lossy().into_owned();
                // provo a uccidere il processo; se ci riesco, 
                // restituisco un messaggio di successo, altrimenti un messaggio di errore
                if p.kill() { 
                    format!("Sent kill signal to {name} ({pid})")
                } else {
                    format!("Could not kill {name} ({pid}); permission denied?")
                }
            }
            None => format!("Process {pid} no longer exists"),
        }
    }
}

/// Esegue il collector in un thread dedicato.
///
/// Invia un [`Event::Snapshot`] ogni `interval_ms` millisecondi (il valore
/// viene riletto a ogni giro, così la UI può cambiarlo al volo) e gestisce
/// i [`Command`] man mano che arrivano. Il thread si ferma quando uno dei due canali si chiude.
pub fn spawn(
    mut collector: Collector,
    tx: Sender<Event>,
    commands: Receiver<Command>, // lo invia il thread principale per chiedere al collector di uccidere un processo
    interval_ms: Arc<AtomicU64>,
) {
    thread::spawn(move || 
        {
            let started = Instant::now();
            let mut last_update: Option<Instant> = None; // ultima volta che abbiamo raccolto i dati
            loop 
            { // inizio del loop infinito del thread del collector
                let next_update = match last_update 
                {
                    None => {
                        #[cfg(debug_assertions)]
                        eprintln!(" last_update è None; riga: {}", line!());
                        started + MINIMUM_CPU_UPDATE_INTERVAL
                        },
                    Some(t) => t + Duration::from_millis(interval_ms.load(Ordering::Relaxed)),
                };

                let wait = next_update.saturating_duration_since(Instant::now()); // quanto tempo dobbiamo aspettare prima di raccogliere i dati

                // sono in ascolto di un comando da parte del thread principale; è bloccante, ma con timeout, così se non arriva nessun comando entro il tempo di attesa, raccoglie i dati
                match commands.recv_timeout(wait)
                {   
                    Ok(Command::Kill(pid)) => { // se arriva un comando di kill, lo esegue e manda un messaggio di notifica al thread principale
                        #[cfg(debug_assertions)]
                        eprintln!("comando ricevuto: Kill({})", pid);
                        if tx.send(Event::Notice(collector.kill(pid))).is_err() 
                        {
                            #[cfg(debug_assertions)]
                            eprintln!("canale chiuso, fermo il collector; riga: {}", line!());
                            break; // se il thread principale ha chiuso il canale (per esempio all'uscita), esco dal loop e termino il thread
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => { // se non arriva nessun comando entro il tempo di attesa, raccoglie i dati e li manda al thread principale
                        #[cfg(debug_assertions)]
                        eprintln!("timeout scaduto, raccolgo i dati; riga: {}", line!());
                        // faccio una fotografia dello stato del sistema e la invio al thread principale
                        let snapshot = collector.collect();
                        last_update = Some(Instant::now());
                        // lo invio al thread principale; se il thread principale ha chiuso il canale (per esempio all'uscita), esco dal loop e termino il thread
                        if tx.send(Event::Snapshot(Box::new(snapshot))).is_err() 
                        {
                            #[cfg(debug_assertions)]
                            eprintln!("canale chiuso, fermo il collector; riga: {}", line!());
                            break;
                        }
                    }
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            } // fine del loop
        });
    }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collects_real_data() {
        let mut c = Collector::new().expect("sysinfo should initialise");
        thread::sleep(MINIMUM_CPU_UPDATE_INTERVAL);
        let snap = c.collect();
        assert!(!snap.cpu_cores.is_empty());
        assert!(snap.mem.total > 0);
        assert!(snap.mem.used <= snap.mem.total);
        assert!(!snap.procs.is_empty());
        assert!(snap.cpu_total >= 0.0);
    }

    #[test]
    fn refuses_to_kill_init_and_self() {
        let c = Collector::new().unwrap();
        assert!(c.kill(1).starts_with("Refusing"));
        assert!(c.kill(std::process::id()).starts_with("Refusing"));
    }
}
