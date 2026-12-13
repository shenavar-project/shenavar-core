//! Attendance policy and calculation. Pure functions over `domain` types; never reads files.

mod month;
mod policy;

pub use month::{
    DayEval, DayKind, DayStatus, Issue, IssueKind, MonthSummary, classify, evaluate_month,
};
pub use policy::{NO_WINDOW, Policy};

use domain::{ApprovalStatus, HourlyLeave, Minutes, Punch, PunchKind, PunchSource};

/// Every term of the day formula, so the UI can show how the result was reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DayBreakdown {
    /// Sum of each in/out pair.
    pub presence: Minutes,
    /// Hourly leave counted as presence (and deducted from the annual quota).
    pub leave: Minutes,
    /// `L`: first presence after core start (0 while `Policy::core_double` is off).
    pub late: Minutes,
    /// `E`: last presence before core end (0 while `Policy::core_double` is off).
    pub early: Minutes,
    /// `presence + leave - L - E`.
    pub worked: Minutes,
    /// Time punched before `count_from` or after `count_until`: not in `presence`, not counted.
    pub outside: Minutes,
    /// Short gaps between pairs (`Policy::gap_free` or less) counted as presence. Already part
    /// of `presence`; kept apart so the formula can show them.
    pub bridged: Minutes,
    /// The fixed day's shortage (`deficit`) counted a second time, because the day passed the
    /// fixed hours (`Policy::fixed_shortage_double`): 0 while that rule is off or the day is
    /// complete in core hours. `result = required - worked + doubled`.
    pub doubled: Minutes,
    /// The day's own shortage against the fixed day: `required` minus the presence inside
    /// `float_start..float_end`, never negative. Overtime outside it doesn't cover a late arrival;
    /// the system shows both (asked 1405/09/11: in 10:05 and out 19:05 is 9:00 worked and still
    /// 2:05 short). `result` stays the net of the two.
    pub deficit: Minutes,
    /// `required - worked + doubled`: positive is deficit, negative is overtime.
    pub result: Minutes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IncompleteReason {
    NoPunches,
    /// Punches don't form in/out pairs. The missing punch is never guessed.
    UnpairedPunch,
    /// A leave that is neither `float_start..first_in`, nor `last_out..float_end`, nor wholly
    /// between first in and last out.
    InvalidLeave,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DayOutcome {
    Complete(DayBreakdown),
    /// Excluded from totals and surfaced as an issue.
    Incomplete(IncompleteReason),
}

/// Computes one day's result from its punches and hourly leaves.
///
/// Work days only: the caller decides whether a date is a work day, weekend or holiday
/// (`Policy::work_days` is not consulted here).
pub fn compute_day(policy: &Policy, punches: &[Punch], leaves: &[HourlyLeave]) -> DayOutcome {
    let raw = match pair_punches(punches) {
        Ok(pairs) => pairs,
        Err(reason) => return DayOutcome::Incomplete(reason),
    };
    let (pairs, outside) = clamp(&raw, policy.count_from, policy.count_until);
    if pairs.is_empty() {
        // Every punch was outside the window: as if there were none, the whole day is owed.
        return DayOutcome::Complete(DayBreakdown {
            presence: Minutes::ZERO,
            leave: Minutes::ZERO,
            late: Minutes::ZERO,
            early: Minutes::ZERO,
            worked: Minutes::ZERO,
            outside,
            bridged: Minutes::ZERO,
            doubled: Minutes::ZERO,
            deficit: policy.required,
            result: policy.required,
        });
    }
    let (pairs, bridged) = bridge(&pairs, policy.gap_free);
    let first_in = pairs[0].0;
    let last_out = pairs[pairs.len() - 1].1;

    // The same hourly leave twice: a submission the new system filed twice when it hiccuped.
    // Count it once, as the system's own day does, instead of calling the day invalid.
    let mut seen: Vec<(Minutes, Minutes)> = Vec::new();
    let leaves: Vec<&HourlyLeave> = leaves
        .iter()
        .filter(|l| l.status != ApprovalStatus::Rejected)
        .filter(|l| {
            let interval = (l.start, l.end);
            if seen.contains(&interval) {
                false
            } else {
                seen.push(interval);
                true
            }
        })
        .collect();
    let mut presence_start = first_in;
    let mut presence_end = last_out;
    let mut leave = Minutes::ZERO;
    let mut mid_day = Vec::new();
    for l in &leaves {
        if l.start >= l.end {
            return DayOutcome::Incomplete(IncompleteReason::InvalidLeave);
        }
        let morning = l.start == policy.float_start && l.end == first_in;
        let evening =
            policy.evening_leave_enabled && l.start == last_out && l.end == policy.float_end;
        if morning && presence_start == first_in {
            presence_start = l.start;
            leave += l.end - l.start;
        } else if evening && presence_end == last_out {
            presence_end = l.end;
            leave += l.end - l.start;
        } else if l.start >= first_in && l.end <= last_out {
            mid_day.push((l.start, l.end));
        } else {
            return DayOutcome::Incomplete(IncompleteReason::InvalidLeave);
        }
    }
    leave += gap_cover(&pairs, &mid_day);

    let presence = pairs.iter().map(|&(i, o)| o - i).sum();
    // Passing the fixed hours: in after core start, or out before core end (a morning or
    // evening leave extends the presence past them, so a booked leave doesn't trigger it).
    let passed_fixed = presence_start > policy.core_start || presence_end < policy.core_end;
    let doubled_shortage = policy.fixed_shortage_double && passed_fixed;
    // Off, the time missed in core hours is simply not present, like any other gap. When the
    // whole shortage doubles instead, `L`/`E` stay 0 and `doubled` carries that penalty, so
    // `required - worked + doubled` still adds up.
    let (late, early) = if policy.core_double && !doubled_shortage {
        (
            (presence_start - policy.core_start).max(Minutes::ZERO),
            (policy.core_end - presence_end).max(Minutes::ZERO),
        )
    } else {
        (Minutes::ZERO, Minutes::ZERO)
    };
    let worked = presence + leave - late - early;
    // What the system calls «کسری»: the fixed day `float_start..float_end` has to be filled. Presence
    // past `float_end` is overtime and never covers a late arrival, so in 10:05 and out 19:05 is
    // 9:00 worked and still 2:05 short (asked 1405/09/11). All counted leave lies inside the window.
    let in_fixed: Minutes = pairs
        .iter()
        .map(|&(i, o)| (o.min(policy.float_end) - i.max(policy.float_start)).max(Minutes::ZERO))
        .sum::<Minutes>()
        + leave;
    let deficit = (policy.required - in_fixed).max(Minutes::ZERO);
    // The fixed day's shortage doubles, not the net one: leaving later buys back one minute per
    // minute of overtime, so the late arrival keeps costing (asked 1405/09/11: in 10:05, out
    // 17:05 → 4:05; out 19:05 → 2:05, not zero).
    let doubled = if doubled_shortage {
        deficit
    } else {
        Minutes::ZERO
    };
    DayOutcome::Complete(DayBreakdown {
        presence,
        leave,
        late,
        early,
        worked,
        outside,
        bridged,
        doubled,
        deficit,
        result: policy.required - worked + doubled,
    })
}

/// Joins intervals whose gap is `gap_free` or less, so the gap counts as presence, and says how
/// much time that added. A longer gap stays as it is (deducted in full). Intervals are sorted
/// and disjoint, as `pair_punches` leaves them.
fn bridge(
    intervals: &[(Minutes, Minutes)],
    gap_free: Minutes,
) -> (Vec<(Minutes, Minutes)>, Minutes) {
    let mut joined: Vec<(Minutes, Minutes)> = Vec::with_capacity(intervals.len());
    let mut bridged = Minutes::ZERO;
    for &(i, o) in intervals {
        match joined.last_mut() {
            Some(last) if i - last.1 <= gap_free => {
                bridged += i - last.1;
                last.1 = o;
            }
            _ => joined.push((i, o)),
        }
    }
    (joined, bridged)
}

/// The presence intervals cut to `from..until`, those wholly outside dropped, and how much was
/// cut. An interval touching the window only at its edge (out at 07:30 sharp) drops out too.
fn clamp(
    intervals: &[(Minutes, Minutes)],
    from: Minutes,
    until: Minutes,
) -> (Vec<(Minutes, Minutes)>, Minutes) {
    let mut outside = Minutes::ZERO;
    let mut kept = Vec::with_capacity(intervals.len());
    for &(i, o) in intervals {
        let (ci, co) = (i.max(from), o.min(until));
        if ci < co {
            outside += (o - i) - (co - ci);
            kept.push((ci, co));
        } else {
            outside += o - i;
        }
    }
    (kept, outside)
}

/// How much of the gaps between presence intervals the mid-day leaves cover: a mid-day leave
/// counts only there (the system clips it the same way), and overlapping leaves count once.
fn gap_cover(intervals: &[(Minutes, Minutes)], leaves: &[(Minutes, Minutes)]) -> Minutes {
    let mut total = Minutes::ZERO;
    for gap in intervals.windows(2) {
        let (gap_start, gap_end) = (gap[0].1, gap[1].0);
        let mut parts: Vec<(Minutes, Minutes)> = leaves
            .iter()
            .map(|&(s, e)| (s.max(gap_start), e.min(gap_end)))
            .filter(|(s, e)| s < e)
            .collect();
        parts.sort();
        let mut covered_to = gap_start;
        for (s, e) in parts {
            let s = s.max(covered_to);
            if e > s {
                total += e - s;
                covered_to = e;
            }
        }
    }
    total
}

/// Drops rejected punches and turns the rest into presence intervals, sorted and disjoint.
///
/// Usually In, Out, In, Out. Overlapping pairs (in 08:11 and 09:41, out 17:11 and 17:44) count
/// once, as their union, which is how the system counts them: presence is wherever more Ins
/// than Outs have happened. That never guesses a punch: an Out with nothing open, or an In
/// still open at the end of the day, makes the day `UnpairedPunch`.
///
/// Missions (`PunchSource::Mission`, each an In at its start and an Out at its end) are paired on
/// their own and are presence too: the day's presence is the union of both. When the other
/// punches don't pair, they are paired again without those inside a mission (its ends included):
/// the mission says where the time went, so a lone entry under it is covered, not unpaired. A
/// punch outside every mission still has to pair.
fn pair_punches(punches: &[Punch]) -> Result<Vec<(Minutes, Minutes)>, IncompleteReason> {
    let live = punches
        .iter()
        .filter(|p| p.status != ApprovalStatus::Rejected);
    let (missions, others): (Vec<Punch>, Vec<Punch>) =
        live.partition(|p| p.source == PunchSource::Mission);
    if missions.is_empty() {
        return pair_plain(others);
    }
    let covered = pair_plain(missions)?;
    let inside = |p: &Punch| covered.iter().any(|&(a, b)| (a..=b).contains(&p.at));
    let own = match pair_plain(others.clone()) {
        Ok(pairs) => pairs,
        Err(IncompleteReason::NoPunches) => Vec::new(),
        Err(e) => match pair_plain(others.into_iter().filter(|p| !inside(p)).collect()) {
            Ok(pairs) => pairs,
            Err(IncompleteReason::NoPunches) => Vec::new(),
            Err(_) => return Err(e),
        },
    };
    Ok(union(covered.into_iter().chain(own)))
}

/// Sorted, disjoint intervals covering `spans` (touching ones joined).
fn union(spans: impl Iterator<Item = (Minutes, Minutes)>) -> Vec<(Minutes, Minutes)> {
    let mut all: Vec<(Minutes, Minutes)> = spans.collect();
    all.sort_unstable();
    let mut out: Vec<(Minutes, Minutes)> = Vec::with_capacity(all.len());
    for (a, b) in all {
        match out.last_mut() {
            Some(last) if a <= last.1 => last.1 = last.1.max(b),
            _ => out.push((a, b)),
        }
    }
    out
}

/// The punches in the order they happened: by time, and within one minute, first the Outs that close
/// what is open, then the Ins, then any Out left (an In and an Out in one minute with nothing open is a
/// zero-length stay). So out at 10:18 and back in at 10:18 leaves the day open at 10:18, whatever
/// order the punches were listed in (1405/09/18: Today called that day incomplete when the Out came
/// last). Every "is the day still open" question asks this order; rejected punches are the caller's.
pub fn in_order(punches: &[Punch]) -> Vec<Punch> {
    let mut sorted = punches.to_vec();
    sorted.sort_by_key(|p| p.at);
    let mut out = Vec::with_capacity(sorted.len());
    let mut open = 0usize;
    for minute in sorted.chunk_by(|a, b| a.at == b.at) {
        let (ins, outs): (Vec<Punch>, Vec<Punch>) =
            minute.iter().partition(|p| p.kind == PunchKind::In);
        let closing = outs.len().min(open);
        out.extend_from_slice(&outs[..closing]);
        out.extend_from_slice(&ins);
        out.extend_from_slice(&outs[closing..]);
        open = (open + ins.len()).saturating_sub(outs.len());
    }
    out
}

/// The In the day is still open on, when its last punch (in `in_order`, rejected ones left out) is an
/// entry: still at work, today.
pub fn open_entry(punches: &[Punch]) -> Option<Punch> {
    let live: Vec<Punch> = punches
        .iter()
        .filter(|p| p.status != ApprovalStatus::Rejected)
        .copied()
        .collect();
    in_order(&live).pop().filter(|p| p.kind == PunchKind::In)
}

/// `pair_punches` for punches of one kind of source, rejected ones already dropped.
fn pair_plain(punches: Vec<Punch>) -> Result<Vec<(Minutes, Minutes)>, IncompleteReason> {
    if punches.is_empty() {
        return Err(IncompleteReason::NoPunches);
    }
    let sorted = in_order(&punches);
    let mut intervals: Vec<(Minutes, Minutes)> = Vec::with_capacity(sorted.len() / 2);
    let mut open = 0u32;
    let mut start = Minutes::ZERO;
    for p in &sorted {
        match p.kind {
            PunchKind::In => {
                if open == 0 {
                    // Back in the minute the last stay ended: one stay, as if never out.
                    start = match intervals.last() {
                        Some(&(from, to)) if to == p.at => {
                            intervals.pop();
                            from
                        }
                        _ => p.at,
                    };
                }
                open += 1;
            }
            PunchKind::Out => {
                open = open.checked_sub(1).ok_or(IncompleteReason::UnpairedPunch)?;
                if open == 0 {
                    intervals.push((start, p.at));
                }
            }
        }
    }
    if open != 0 {
        return Err(IncompleteReason::UnpairedPunch);
    }
    Ok(intervals)
}

/// Earliest clock time to punch out with zero deficit, while the last punch is an open In.
/// `None` when not currently clocked in, or the earlier punches don't pair.
/// Also `None` when an evening leave is already booked: the trial exit never matches its start.
pub fn earliest_exit(
    policy: &Policy,
    punches: &[Punch],
    leaves: &[HourlyLeave],
) -> Option<Minutes> {
    exit_for(policy, punches, leaves, Minutes::ZERO)
}

/// Earliest clock time to punch out so the day's result is at most `target` (positive =
/// deficit): `earliest_exit` is `target` 0, and `-balance` clears a period's balance so far.
/// The last open In itself when even leaving right away meets it; `None` as for
/// `earliest_exit`, or when not even leaving at `count_until` would (time after it never
/// counts, so the answer is never later than that).
///
/// Searches over `compute_day` (the result only falls as the exit moves later) rather than
/// using a closed form, so it can never drift from the day formula.
pub fn exit_for(
    policy: &Policy,
    punches: &[Punch],
    leaves: &[HourlyLeave],
    target: Minutes,
) -> Option<Minutes> {
    let last = open_entry(punches)?;
    let mut day = punches.to_vec();
    day.push(Punch {
        kind: PunchKind::Out,
        status: ApprovalStatus::Pending,
        ..last
    });
    let mut result_if_out_at = |t: Minutes| {
        day.last_mut().expect("pushed above").at = t;
        match compute_day(policy, &day, leaves) {
            DayOutcome::Complete(b) => Some(b.result),
            DayOutcome::Incomplete(_) => None,
        }
    };

    let (mut lo, mut hi) = (last.at, last.at + Minutes::hm(24, 0));
    if result_if_out_at(hi)? > target {
        return None;
    }
    while lo < hi {
        let mid = Minutes((lo.0 + hi.0) / 2);
        if result_if_out_at(mid)? <= target {
            hi = mid;
        } else {
            lo = mid + Minutes(1);
        }
    }
    Some(lo)
}

/// Signed sum of complete days; overtime offsets deficit. Incomplete days are excluded.
pub fn month_balance(days: &[DayOutcome]) -> Minutes {
    days.iter()
        .filter_map(|d| match d {
            DayOutcome::Complete(b) => Some(b.result),
            DayOutcome::Incomplete(_) => None,
        })
        .sum()
}
