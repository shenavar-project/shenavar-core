use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;

use async_trait::async_trait;
use domain::{ApprovalStatus, DateRange, Leave, LeaveKind, Punch, PunchKind, PunchSource};
use serde::{Deserialize, Serialize};

use crate::{AttendanceProvider, Credentials, ProviderError, Request, RequestId, Result, Session};

/// One persona's data, as stored in `fixtures/`. Holds no credentials.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MockData {
    pub username: String,
    pub full_name: String,
    pub punches: Vec<Punch>,
    pub leaves: Vec<Leave>,
}

/// In-process fake for fast tests. Accepts any non-empty password unless `with_password` is set.
pub struct MockProvider {
    password: Option<String>,
    state: Mutex<State>,
}

enum Target {
    Punch(usize),
    Leave(usize),
    /// The In at this index and the Out after it.
    Mission(usize),
}

struct State {
    data: MockData,
    sessions: Vec<String>,
    next_id: u32,
    requests: HashMap<String, Target>,
    fail_next: Option<ProviderError>,
}

impl MockProvider {
    pub fn new(data: MockData) -> Self {
        MockProvider {
            password: None,
            state: Mutex::new(State {
                data,
                sessions: Vec::new(),
                next_id: 1,
                requests: HashMap::new(),
                fail_next: None,
            }),
        }
    }

    /// Loads a persona from a fixture file such as `fixtures/mehr-1405/punctual.json`.
    pub fn from_file(path: &Path) -> std::io::Result<Self> {
        let data = serde_json::from_str(&std::fs::read_to_string(path)?)?;
        Ok(MockProvider::new(data))
    }

    pub fn with_password(mut self, password: &str) -> Self {
        self.password = Some(password.to_owned());
        self
    }

    /// Simulates the server dropping every session.
    pub fn expire_sessions(&self) {
        self.lock().sessions.clear();
    }

    /// The next provider call fails with `err`.
    pub fn fail_next(&self, err: ProviderError) {
        self.lock().fail_next = Some(err);
    }

    /// Simulates an approver acting on a submitted request.
    pub fn set_status(&self, id: &RequestId, status: ApprovalStatus) {
        let mut st = self.lock();
        match st.requests.get(&id.0) {
            Some(&Target::Punch(i)) => st.data.punches[i].status = status,
            Some(&Target::Leave(i)) => st.data.leaves[i].status = status,
            Some(&Target::Mission(i)) => {
                st.data.punches[i].status = status;
                st.data.punches[i + 1].status = status;
            }
            None => panic!("unknown request {id:?}"),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().expect("mock state poisoned")
    }

    fn check(&self, s: &Session) -> Result<std::sync::MutexGuard<'_, State>> {
        let mut st = self.lock();
        if let Some(err) = st.fail_next.take() {
            return Err(err);
        }
        if !st.sessions.contains(&s.token) {
            return Err(ProviderError::SessionExpired);
        }
        Ok(st)
    }
}

#[async_trait]
impl AttendanceProvider for MockProvider {
    async fn login(&self, creds: &Credentials) -> Result<Session> {
        let mut st = self.lock();
        if let Some(err) = st.fail_next.take() {
            return Err(err);
        }
        let password_ok = match &self.password {
            Some(p) => *p == creds.password,
            None => !creds.password.is_empty(),
        };
        if creds.username != st.data.username || !password_ok {
            return Err(ProviderError::InvalidCredentials);
        }
        let token = format!("mock-session-{}", st.next_id);
        st.next_id += 1;
        st.sessions.push(token.clone());
        Ok(Session {
            token,
            full_name: st.data.full_name.clone(),
        })
    }

    async fn punches(&self, s: &Session, range: DateRange) -> Result<Vec<Punch>> {
        let st = self.check(s)?;
        Ok(st
            .data
            .punches
            .iter()
            .filter(|p| range.contains(p.date))
            .copied()
            .collect())
    }

    async fn leaves(&self, s: &Session, range: DateRange) -> Result<Vec<Leave>> {
        let st = self.check(s)?;
        Ok(st
            .data
            .leaves
            .iter()
            .filter(|l| range.contains(l.date))
            .cloned()
            .collect())
    }

    async fn submit(&self, s: &Session, req: Request) -> Result<RequestId> {
        let mut st = self.check(s)?;
        let id = format!("R{}", st.next_id);
        st.next_id += 1;
        let target = match req {
            Request::HourlyLeave {
                date, start, end, ..
            } => {
                if start >= end {
                    return Err(ProviderError::Refused(
                        "leave must end after it starts".into(),
                    ));
                }
                let kind = LeaveKind::Hourly { start, end };
                st.data.leaves.push(Leave {
                    id: id.clone(),
                    date,
                    kind,
                    status: ApprovalStatus::Pending,
                });
                Target::Leave(st.data.leaves.len() - 1)
            }
            Request::DailyLeave { date, .. }
            | Request::SickLeave { date, .. }
            | Request::WomenLeave { date, .. }
            | Request::UnpaidLeave { date, .. } => {
                let kind = match req {
                    Request::SickLeave { .. } => LeaveKind::Sick,
                    Request::WomenLeave { .. } => LeaveKind::Women,
                    Request::UnpaidLeave { .. } => LeaveKind::Unpaid,
                    _ => LeaveKind::Daily,
                };
                st.data.leaves.push(Leave {
                    id: id.clone(),
                    date,
                    kind,
                    status: ApprovalStatus::Pending,
                });
                Target::Leave(st.data.leaves.len() - 1)
            }
            // The in-process fake keeps no overtime permits: they change no figure.
            Request::OvertimePermit { .. } => return Ok(RequestId(id)),
            Request::ManualPunch { date, at, kind, .. } => {
                let status = ApprovalStatus::Pending;
                st.data.punches.push(Punch {
                    date,
                    at,
                    kind,
                    status,
                    source: PunchSource::Manual,
                });
                Target::Punch(st.data.punches.len() - 1)
            }
            Request::Mission {
                date, start, end, ..
            } => {
                for (at, kind) in [(start, PunchKind::In), (end, PunchKind::Out)] {
                    st.data.punches.push(Punch {
                        date,
                        at,
                        kind,
                        status: ApprovalStatus::Pending,
                        source: PunchSource::Mission,
                    });
                }
                Target::Mission(st.data.punches.len() - 2)
            }
            // The in-process fake doesn't edit in place.
            Request::Edit { .. } => {
                return Err(ProviderError::Unsupported("editing a request".into()));
            }
        };
        st.requests.insert(id.clone(), target);
        Ok(RequestId(id))
    }
}
