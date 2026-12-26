//! Short-lived, task-scoped requests. No tool worker waits for a user, and no SQL runs to estimate a write.
use super::*;
use std::time::{Duration, Instant};

#[derive(Serialize)]
struct Pending {
    id: String,
    task: TaskId,
    reason: String,
    #[serde(skip)]
    project: Option<String>,
    connection: Option<String>,
    #[serde(skip)]
    operation: Option<Operation>,
    #[serde(rename = "operation")]
    display: Option<Value>,
    #[serde(skip)]
    target: Option<String>,
    #[serde(skip)]
    at: Instant,
}

#[derive(Default)]
pub(super) struct Requests {
    pending: Vec<Pending>,
    replies: Arc<Mutex<VecDeque<Reply>>>,
}

struct Reply {
    task: TaskId,
    id: String,
    at: Instant,
    connection: String,
    answer: Option<Value>,
}

// Each accepted request reserves a reply until consumed or expired, including while its job runs.
const MAX_REQUESTS: usize = 64;
const TTL: Duration = Duration::from_secs(300);

impl Requests {
    fn expire(&mut self) {
        self.pending.retain(|p| p.at.elapsed() < TTL);
        self.replies.lock().unwrap_or_else(|p| p.into_inner()).retain(|r| r.answer.is_none() || r.at.elapsed() < TTL);
    }

    pub(super) fn invalidate(&mut self, connection: &str, affected: impl Fn(TaskId) -> bool) {
        self.replies
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .retain(|r| r.connection != connection || !affected(r.task));
        self.pending.retain(|p| p.connection.as_deref() != Some(connection) || !affected(p.task));
    }

    pub(super) fn enqueue(
        &mut self,
        task: TaskId,
        c: Option<&Connection>,
        project: Option<String>,
        reason: String,
        operation: Option<Operation>,
    ) -> Result<Value, PluginError> {
        self.expire();
        if self.pending.len() + self.replies.lock().unwrap_or_else(|p| p.into_inner()).len() >= MAX_REQUESTS
            || self.pending.iter().any(|p| p.task == task)
        {
            return Ok(json!({"status":"busy","executed":false}));
        }
        if operation.as_ref().is_some_and(|op| {
            op.sql.trim().is_empty()
                || op.sql.len() > 16384
                || op.params.len() > 256
                || json!(op.params).to_string().len() > 16384
        }) {
            return Err(refused(crate::Refusal::access()));
        }
        let id = uuid::Uuid::new_v4().to_string();
        self.pending.push(Pending {
            id: id.clone(),
            task,
            reason,
            project,
            // Keep integers outside the JavaScript number round trip.
            display: operation.as_ref().map(|op| {
                json!({
                    "action":op.action,"sql":op.sql,"paramsText":json!(op.params).to_string()
                })
            }),
            operation,
            at: Instant::now(),
            connection: c.map(|c| c.id.clone()),
            target: c.map(secret_key),
        });
        Ok(json!({"status":"pending","request":id,"executed":false}))
    }

    pub(super) fn granted(&mut self, task: TaskId, connection: &str, request: Option<&str>) {
        self.expire();
        let Some(i) = self
            .pending
            .iter()
            .position(|p| p.task == task && p.connection.is_none() && request == Some(p.id.as_str()))
        else {
            return;
        };
        let id = self.pending.remove(i).id;
        self.replies.lock().unwrap_or_else(|p| p.into_inner()).push_back(Reply {
            task,
            id,
            connection: connection.to_owned(),
            at: Instant::now(),
            answer: Some(json!({"status":"granted","connection":connection})),
        });
    }

    pub(super) fn remove_unbound(&mut self, project: &str) {
        self.pending.retain(|p| p.project.as_deref() != Some(project));
    }

    pub(super) fn read(&mut self, p: ToolCallParams, project: String) -> Result<Value, PluginError> {
        let reason = p.arguments["reason"].as_str().unwrap_or_default().trim();
        if reason.is_empty() || reason.len() > 1024 {
            return Err(refused(crate::Refusal::access()));
        }
        let op = p.arguments["sql"].as_str().map(|sql| Operation {
            action: Action::Query,
            offset: 0,
            cell: None,
            search: String::new(),
            table: None,
            schema: None,
            sql: sql.into(),
            params: p.arguments["params"].as_array().cloned().unwrap_or_default(),
        });
        self.enqueue(p.task, None, Some(project), reason.into(), op)
    }

    pub(super) fn status(&mut self, p: ToolCallParams) -> Result<Value, PluginError> {
        self.expire();
        let id = p.arguments["request"].as_str().unwrap_or_default();
        if self.pending.iter().any(|r| r.task == p.task && r.id == id) {
            return Ok(json!({"status":"pending"}));
        }
        let mut replies = self.replies.lock().unwrap_or_else(|p| p.into_inner());
        let Some(index) = replies.iter().position(|r| r.task == p.task && r.id == id) else {
            return Ok(json!({"status":"unavailable"}));
        };
        let Some(answer) = replies[index].answer.take() else {
            return Ok(json!({"status":"pending"}));
        };
        replies.remove(index);
        Ok(answer)
    }
}

#[derive(Deserialize)]
struct Scope {
    project: String,
    task: TaskId,
    #[serde(default)]
    record: Option<String>,
}

// A worker may be refused, dropped or panic after dispatch. Never leave an orphaned pending reply.
struct Completion {
    replies: Arc<Mutex<VecDeque<Reply>>>,
    request: String,
    started: bool,
}

impl Completion {
    fn finish(&self, answer: Value) {
        let mut replies = self.replies.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(r) = replies.iter_mut().find(|r| r.id == self.request && r.answer.is_none()) {
            r.at = Instant::now();
            r.answer = Some(answer);
        }
    }
}

impl Drop for Completion {
    fn drop(&mut self) {
        if self.started {
            self.finish(json!({"status":"unknown","retry":false}));
        } else {
            self.finish(json!({"status":"failed","executed":false}));
        }
    }
}

impl Database {
    pub(super) fn task_project(&self, task: TaskId) -> Result<String, PluginError> {
        self.host()?
            .overview()?
            .tasks
            .into_iter()
            .find(|t| t.id == task)
            .map(|t| t.project)
            .ok_or_else(|| refused(crate::Refusal::access()))
    }

    pub(super) fn activity(&mut self, args: Value) -> Result<Value, PluginError> {
        let Scope { project, task, record } = parse(args)?;
        self.requests.expire();
        let connections = self.connections(&project)?;
        let targets: HashMap<_, _> = connections.iter().map(|c| (c.id.clone(), secret_key(c))).collect();
        let history = self.history.lock().unwrap_or_else(|p| p.into_inner());
        let mut records =
            history.iter().rev().filter(|(id, r)| r.task == Some(task) && targets.get(id) == Some(&r.target));
        if let Some(record) = record {
            let result = records.find(|(_, r)| r.id == record).and_then(|(_, r)| r.result.clone());
            drop(history);
            return to_value(result.as_deref());
        }
        let records: Vec<_> = records
            .take(30)
            .map(|(id, r)| {
                json!({
                    "connection":id,"record":r,"available":r.result.is_some(),
                    "rows":r.result.as_ref().map(|out|out.rows.len()),
                    "elapsedMs":r.result.as_ref().map(|out|out.elapsed_ms)
                })
            })
            .collect();
        drop(history);
        let pending = self.requests.pending.iter().find(|p| {
            p.task == task
                && p.project.as_ref().is_none_or(|v| v == &project)
                && p.connection.as_ref().is_none_or(|id| targets.contains_key(id))
        });
        let expires = pending.map(|p| TTL.saturating_sub(p.at.elapsed()).as_millis() as u64);
        Ok(json!({"records":records,"pending":pending,"expiresInMs":expires}))
    }

    pub(super) fn resolve(&mut self, args: Value) -> Result<Job, PluginError> {
        #[derive(Deserialize)]
        struct Decision {
            project: String,
            task: TaskId,
            id: String,
            request: String,
            decision: String,
            target: Target,
        }
        let Decision { project, task, id, request, decision, target } = parse(args)?;
        self.requests.expire();
        let denied = || refused(crate::Refusal::access());
        let i = self.requests.pending.iter().position(|p| p.task == task && p.id == request).ok_or_else(denied)?;
        let p = &self.requests.pending[i];
        let c = self.connection(&project, &id)?;
        if p.project.as_ref().is_some_and(|v| v != &project)
            || (decision != "deny" && (self.task_project(task)? != project || c.target != target))
        {
            return Err(denied());
        }
        let job: Job = match decision.as_str() {
            "deny" => Box::new(|| Ok(json!({"status":"denied"}))),
            "read" if p.connection.is_none() && task_access(&self.grants(&project)?, task, &id).0.is_none() => {
                self.set_grant(&project, Some(task), &id, Some(Access::Read))?;
                {
                    let connection = id.clone();
                    Box::new(move || Ok(json!({"status":"granted","connection":connection})))
                }
            }
            "once" => {
                let op = p.operation.clone().ok_or_else(denied)?;
                let level = match op.action {
                    Action::Query if p.connection.is_none() => Access::Read,
                    Action::Execute
                        if p.connection.as_ref() == Some(&id)
                            && p.target.as_ref() == Some(&secret_key(&c))
                            && task_access(&self.grants(&project)?, task, &id).0 == Some(Access::Ask) =>
                    {
                        Access::Write
                    }
                    _ => return Err(denied()),
                };
                self.execute(c, Some(task), op, level, Some(request.clone()))?
            }
            _ => return Err(denied()),
        };
        // Consume before scheduling the job: repeated clicks can never start a second execution.
        self.requests.pending.remove(i);
        let mut completion =
            Completion { replies: self.requests.replies.clone(), request: request.clone(), started: false };
        completion.replies.lock().unwrap_or_else(|p| p.into_inner()).push_back(Reply {
            task,
            id: request,
            connection: id,
            at: Instant::now(),
            answer: None,
        });
        if decision != "once" {
            let answer = job()?;
            completion.finish(answer.clone());
            return Ok(Box::new(move || Ok(answer)));
        }
        Ok(Box::new(move || {
            completion.started = true;
            let result = job();
            let answer = match &result {
                Ok(data) => json!({"status":"completed","result":data}),
                Err(_) => json!({"status":"failed","retry":false}),
            };
            completion.finish(answer);
            result
        }))
    }
}
