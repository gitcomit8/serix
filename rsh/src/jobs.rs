/* Bounded shell-owned background job table. */

use alloc::{string::String, vec::Vec};
use ulib::{println, serix_wait, serix_wait_nohang};

const MAX_JOBS: usize = 32;

struct Job {
	pid: i64,
	name: String,
	stopped: bool,
	result: Option<Result<i32, i64>>,
}

pub struct Jobs {
	entries: Vec<Job>,
}

impl Jobs {
	pub fn new() -> Self {
		Self {
			entries: Vec::new(),
		}
	}

	pub fn is_full(&self) -> bool {
		self.entries.len() >= MAX_JOBS
	}

	pub fn add(&mut self, pid: i64, name: String) {
		self.entries.push(Job {
			pid,
			name,
			stopped: false,
			result: None,
		});
	}

	/* Reap finished children even while the shell is waiting for input. */
	pub fn poll(&mut self) {
		for job in self.entries.iter_mut().filter(|job| job.result.is_none()) {
			let (child, status) = serix_wait_nohang(job.pid);
			if child == job.pid {
				job.result = Some(Ok(status >> 8));
			} else if child < 0 {
				job.result = Some(Err(child));
			}
		}
	}

	/* Suspend or resume only a live job recorded by this shell. */
	pub fn control(&mut self, args: &[String], stop: bool) -> i32 {
		self.poll();
		let [arg] = args else { return 2; };
		let Ok(pid) = arg.parse::<i64>() else { return 2; };
		let Some(job) = self.entries.iter_mut().find(|j| j.pid == pid && j.result.is_none()) else {
			println!("unknown job");
			return 1;
		};
		let signal = if stop { 19 } else { 18 };
		if ulib::serix_signal(ulib::ROOT_CAP, pid as u64, signal) != 0 {
			println!("cannot change job state");
			return 1;
		}
		job.stopped = stop;
		println!("{} {}", pid, if stop { "stopped" } else { "continued" });
		0
	}

	pub fn list(&mut self) {
		self.poll();
		if self.entries.is_empty() {
			println!("no jobs");
		}
		for job in &self.entries {
			match job.result {
				None if job.stopped => println!("{} stopped {}", job.pid, job.name),
				None => println!("{} running {}", job.pid, job.name),
				Some(Ok(code)) => println!("{} done {} {}", job.pid, code, job.name),
				Some(Err(error)) => println!("{} wait error {} {}", job.pid, error, job.name),
			}
		}
	}

	/* Return and consume one completed job, waiting if it is still running. */
	fn finish(&mut self, index: usize) -> i32 {
		if self.entries[index].stopped && self.entries[index].result.is_none() {
			println!("resume the stopped job before waiting");
			return 1;
		}
		let job = self.entries.remove(index);
		let result = job.result.unwrap_or_else(|| {
			let (child, status) = serix_wait(job.pid);
			if child == job.pid {
				Ok(status >> 8)
			} else {
				Err(child)
			}
		});
		match result {
			Ok(code) => {
				println!("{} exited {}", job.pid, code);
				code
			}
			Err(error) => {
				println!("{} wait failed ({})", job.pid, error);
				1
			}
		}
	}

	pub fn wait(&mut self, args: &[String]) -> i32 {
		self.poll();
		match args {
			[] => {
				let mut status = 0;
				if self.entries.iter().any(|j| j.stopped && j.result.is_none()) {
					println!("resume stopped jobs before waiting");
					return 1;
				}
				while !self.entries.is_empty() {
					status = self.finish(0);
				}
				status
			}
			[name] => {
				let Ok(pid) = name.parse::<i64>() else {
					println!("usage: wait [PID]");
					return 2;
				};
				match self.entries.iter().position(|job| job.pid == pid) {
					Some(index) => self.finish(index),
					None => {
						println!("unknown job");
						1
					}
				}
			}
			_ => {
				println!("usage: wait [PID]");
				2
			}
		}
	}
}
