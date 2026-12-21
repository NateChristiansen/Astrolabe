#!/usr/bin/env python3
"""How orchestrated work spent its time and tokens, from frozen records.

Reads a frozen folder (copies of Claude transcripts, Codex rollouts and a mirror of
the notes repository) and one pinned notes commit, and prints a JSON report. It reads
only those copies and writes nothing else, so two runs on the same inputs give the
same bytes.

Layout of the frozen folder:
  claude-projects/   a copy of the Claude transcripts folder
  codex-*/           copies of Codex rollout folders (.jsonl or .jsonl.zst)
  notes.git          a mirror of the notes repository

The measures and what each can't see are defined in the notes, beside the brief
that asked for this. In short: the notes give each effort's status over time; the
transcripts give who launched which worker, when a dispatcher first looked at a
worker's save, how many workers were live, commits after review, tokens and the
owner's messages. Token rules follow claude_usage_audit.py and
codex_usage_audit.py: one effort and no initiative counts toward that effort;
everything else is shared.
"""
import argparse
import bisect
import collections
import datetime as dt
import json
import os
import re
import statistics
import subprocess
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import claude_usage_audit as cua  # noqa: E402

UTC = dt.timezone.utc
LIVE = dt.timedelta(minutes=10)
BUSY = dt.timedelta(minutes=5)
WAVE = dt.timedelta(minutes=15)
LAUNCH = re.compile(r'--effort[ =](\d+)\b[^"\n]{0,80}--worker|--worker\b[^"\n]{0,80}--effort[ =](\d+)\b')
SELF_ACTIVATE = re.compile(r'^\s*astrolabe(?:\.exe)?\s+(?:activate|effort\s+new)\b')
BOUND_ANY = re.compile(r'is on in this session for (effort (\d+)|initiative ([\w-]+))')
NOTE_REF = re.compile(r'efforts/\d{4}/[\w-]+/(\d{4})-')
HANDOFF_REF = re.compile(r'\.handoffs/[\w.-]+/(\d{3,4})-')
EFFORT_CMD = re.compile(r'astrolabe(?:\.exe)?\s+(?:effort|activate)\b[^"\n]{0,60}?\b(\d{3,4})\b')
INITIATIVE_REF = re.compile(r'initiatives/([\w-]+)\.md|astrolabe(?:\.exe)?\s+initiative\s+\w+\s+([\w-]+)')
BOARD = re.compile(r'astrolabe(?:\.exe)?\s+(?:home|status|board)\b')
COMMIT = re.compile(r'\bgit\b(?:\s+-C\s+\S+)?\s+commit\b')
SESSION_ID = re.compile(r'\b([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})\b')
TASK_ID = re.compile(r'running in background with ID: (\w+)')
NOTICE_TASK = re.compile(r'<task-id>(\w+)</task-id>')
MACHINE = re.compile(r'\b(pc|deck|decks|mac|lock|queue|run|runs|headed|machine|worktree|oled|lcd)\b', re.I)
OWNER_LOOK = re.compile(r"\bowner(?:'s)?\s+(?:look|play|pick|review|verdict|yes)", re.I)
EVAL = re.compile(r'eval filed this|filed by an eval|eval run filed', re.I)
# Set from the command line: named groups of initiatives, and efforts left out.
GROUPS = {}
EXCLUDED = set()
NOT_OWNER = ('<', '[Request interrupted', '[Image', 'This session is being continued',
             'Caveat:', 'Another Claude session sent', 'Stop hook feedback')


def utc(stamp):
    return dt.datetime.fromisoformat(stamp.replace('Z', '+00:00')).astimezone(UTC)


def iso(moment):
    return moment.astimezone(UTC).strftime('%Y-%m-%dT%H:%M:%SZ') if moment else None


def hours(delta):
    return round(delta.total_seconds() / 3600, 2)


def minutes(delta):
    return round(delta.total_seconds() / 60, 1)


# ---------------------------------------------------------------- notes


def front_matter(text):
    fields = {}
    if not text.startswith('---'):
        return fields
    for line in text.split('\n---', 1)[0].splitlines()[1:]:
        key, sep, value = line.partition(':')
        if sep and not key.startswith(' '):
            value = value.strip()
            if len(value) >= 2 and value[0] == value[-1] and value[0] in '"\'':
                value = value[1:-1]
            fields[key.strip()] = value
    return fields


def git(repo, *args):
    return subprocess.run(('git', '-C', repo) + args, check=True, capture_output=True,
                          text=True, encoding='utf-8', errors='replace').stdout


def cat_files(repo, specs):
    """Contents of many `commit:path` specs through one git cat-file --batch."""
    data = '\n'.join(specs).encode() + b'\n'
    out = subprocess.run(('git', '-C', repo, 'cat-file', '--batch'), input=data, check=True,
                         capture_output=True).stdout
    found, at = {}, 0
    for spec in specs:
        end = out.index(b'\n', at)
        header = out[at:end].split()
        at = end + 1
        if header[-1] == b'missing':
            found[spec] = ''
            continue
        size = int(header[2])
        found[spec] = out[at:at + size].decode('utf-8', 'replace')
        at += size + 1
    return found


def notes_timeline(repo, commit, since):
    """{effort number: [save, ...]} from every commit that touched an effort note."""
    log = git(repo, 'log', '--reverse', '--format=@%H\t%cI\t%s', '--name-only',
              f'--since={(since - dt.timedelta(days=40)).isoformat()}', commit, '--', 'efforts')
    changes = []
    sha = when = subject = None
    for line in log.splitlines():
        if line.startswith('@'):
            sha, stamp, subject = line[1:].split('\t', 2)
            when = utc(stamp)
        elif line.strip():
            found = re.search(r'/(\d{4})-[^/]*\.md$', line)
            if found:
                changes.append((when, sha, subject, int(found[1]), line))
    texts = cat_files(repo, [f'{sha}:{path}' for _, sha, _, _, path in changes])
    timeline = collections.defaultdict(list)
    for when, sha, subject, number, path in changes:
        text = texts[f'{sha}:{path}']
        if not text:
            continue
        fields = front_matter(text)
        timeline[number].append({
            'time': when, 'status': fields.get('status', ''), 'wait': fields.get('waits_for', ''),
            'initiative': fields.get('initiative', ''), 'session': fields.get('session', ''),
            'saved_by': fields.get('saved_by', ''), 'repo': fields.get('repo', ''),
            'subject': subject, 'path': path})
    finals = cat_files(repo, sorted({f'{commit}:{s[-1]["path"]}' for s in timeline.values()}))
    bodies = {}
    for number, saves in timeline.items():
        bodies[number] = finals.get(f'{commit}:{saves[-1]["path"]}', '')
    return timeline, bodies


# ---------------------------------------------------------------- transcripts


def new_session(sid, provider):
    return {'id': sid, 'provider': provider, 'times': [], 'efforts': set(), 'initiatives': set(),
            'worker': False, 'launches': [], 'refs': [], 'notices': [], 'owner': [],
            'commits': [], 'tokens': collections.Counter(), 'first_prompt': None,
            'bg_tasks': {}}


SENT = []


def drop_sent(session):
    """A Codex user message that another session's command sent is the dispatcher's, not the owner's."""
    for when, text in session.pop('owner_text', []):
        key = text[:60]
        if len(key) >= 20 and any(key in sent for sent in SENT):
            session['owner'].remove(when)


def squash(text):
    """Text reduced to letters and digits, to match a message against the command that sent it."""
    return re.sub(r'(?:\\n|\\t|[^a-z0-9])+', '', text.lower())


def refs_in(text):
    """Efforts and initiatives a tool call's input names."""
    efforts = {int(n) for n in NOTE_REF.findall(text)}
    efforts |= {int(n) for n in HANDOFF_REF.findall(text)}
    efforts |= {int(n) for n in EFFORT_CMD.findall(text)}
    initiatives = {a or b for a, b in INITIATIVE_REF.findall(text)}
    if BOARD.search(text):
        initiatives.add('*')
    return efforts, initiatives


def launched(text):
    return {int(a or b) for a, b in LAUNCH.findall(text)}


def owner_text(entry):
    if entry.get('isMeta') or entry.get('isCompactSummary'):
        return None
    content = (entry.get('message') or {}).get('content')
    if isinstance(content, list):
        if any(isinstance(p, dict) and p.get('type') == 'tool_result' for p in content):
            return None
        content = ''.join(p.get('text') or '' for p in content
                          if isinstance(p, dict) and p.get('type') == 'text')
    if not isinstance(content, str):
        return None
    text = content.strip()
    if not text or text.startswith(NOT_OWNER):
        return None
    return text


def user_text(entry):
    content = (entry.get('message') or {}).get('content')
    if isinstance(content, list):
        return ''.join(cua.text_of(p.get('content')) if p.get('type') == 'tool_result'
                       else (p.get('text') or '') for p in content if isinstance(p, dict))
    return content if isinstance(content, str) else ''


def read_claude(root, since, until):
    """Claude sessions: one per top-level transcript id, subagents folded into the parent."""
    sessions = {}
    seen_records, requests = set(), {}
    files = []
    for folder, _, names in os.walk(root):
        for name in names:
            path = os.path.join(folder, name)
            if name.endswith('.jsonl') and os.path.getmtime(path) >= since.timestamp():
                files.append(path)
    files.sort()
    for path in files:
        rel = os.path.relpath(path, root).split(os.sep)
        sub = 'subagents' in rel
        sid = rel[-3] if sub else rel[-1][:-6]
        session = sessions.setdefault(sid, new_session(sid, 'claude'))
        pending = {}
        with open(path, encoding='utf-8', errors='replace') as lines:
            for line in lines:
                if '"type":"assistant"' not in line and '"type":"user"' not in line:
                    continue
                try:
                    entry = json.loads(line)
                    when = utc(entry['timestamp'])
                except (ValueError, KeyError, TypeError, AttributeError):
                    continue
                key = entry.get('uuid')
                # A resumed or forked file repeats earlier records: count them once, but
                # still read bindings from them, since the copy is bound as well.
                copied = key in seen_records
                seen_records.add(key)
                kind = entry.get('type')
                message = entry.get('message') or {}
                content = message.get('content')
                if not since <= when < until:
                    copied = True
                if kind == 'user':
                    text = user_text(entry)
                    for part in content if isinstance(content, list) else ():
                        if isinstance(part, dict) and part.get('tool_use_id') in pending:
                            what, worker = pending.pop(part['tool_use_id'])
                            said = cua.text_of(part.get('content'))
                            if what == 'bind' and not sub:
                                for _, effort, initiative in BOUND_ANY.findall(said[:600]):
                                    if effort:
                                        session['efforts'].add(int(effort))
                                    if initiative:
                                        session['initiatives'].add(initiative)
                                    session['worker'] |= worker and bool(effort)
                                for effort in cua.CREATED.findall(said):
                                    session['efforts'].add(int(effort))
                            if what[0] == 'launch':
                                task = TASK_ID.search(said)
                                if task:
                                    session['bg_tasks'][task[1]] = what[1]
                    if sub or copied:
                        continue
                    said = owner_text(entry)
                    if said is not None:
                        if session['first_prompt'] is None:
                            session['first_prompt'] = when
                        session['owner'].append(when)
                    elif text:
                        ids = set(SESSION_ID.findall(text)) - {sid}
                        tasks = NOTICE_TASK.findall(text)
                        if ids or tasks:
                            session['notices'].append((when, ids, tasks))
                        if session['first_prompt'] is None and not entry.get('isMeta'):
                            session['first_prompt'] = when
                    continue
                if not copied:
                    session['times'].append(when)
                for part in content if isinstance(content, list) else ():
                    if not isinstance(part, dict) or part.get('type') != 'tool_use':
                        continue
                    data = part.get('input') or {}
                    raw = json.dumps(data, sort_keys=True)
                    command = data.get('command') if isinstance(data.get('command'), str) else ''
                    if SELF_ACTIVATE.match(command):
                        pending[part.get('id')] = ('bind', '--worker' in command)
                    if copied:
                        continue
                    if not sub and not SELF_ACTIVATE.match(command):
                        for effort in launched(raw):
                            session['launches'].append((when, effort))
                            pending[part.get('id')] = (('launch', effort), False)
                    efforts, initiatives = refs_in(raw)
                    if efforts or initiatives:
                        session['refs'].append((when, efforts, initiatives))
                    if command and COMMIT.search(command):
                        session['commits'].append(when)
                    if 'codex' in raw:
                        SENT.append(squash(raw))
                usage = message.get('usage')
                rid = message.get('id') or key
                if copied or not usage or message.get('model') in (None, '<synthetic>'):
                    continue
                # A response is logged once per content block; the last line has the final usage.
                owner_of = requests.setdefault(rid, sid)
                if owner_of == sid:
                    session.setdefault('rows', {})[rid] = {
                        'fresh': usage.get('input_tokens') or 0,
                        'write': usage.get('cache_creation_input_tokens') or 0,
                        'read': usage.get('cache_read_input_tokens') or 0,
                        'out': usage.get('output_tokens') or 0}
    for session in sessions.values():
        rows = session.pop('rows', {})
        for row in rows.values():
            session['tokens'].update(row)
        session['tokens']['requests'] = len(rows)
    return sessions


def rollout_lines(path):
    if path.endswith('.zst'):
        from compression import zstd
        with open(path, 'rb') as packed:
            return zstd.decompress(packed.read()).decode('utf-8', 'replace').splitlines()
    with open(path, encoding='utf-8', errors='replace') as lines:
        return lines.read().splitlines()


def read_codex(roots, since, until):
    """Codex sessions keyed by thread id; a record seen in two copies counts once."""
    sessions = {}
    seen = set()
    files = sorted(os.path.join(folder, name) for root in roots for folder, _, names in os.walk(root)
                   for name in names if name.endswith(('.jsonl', '.jsonl.zst')))
    for path in files:
        sid = None
        session = None
        pending = {}
        last_total = None
        for line in rollout_lines(path):
            try:
                entry = json.loads(line)
                when = utc(entry['timestamp'])
            except (ValueError, KeyError, TypeError, AttributeError):
                continue
            payload = entry.get('payload') or {}
            if not isinstance(payload, dict):
                continue
            kind, typ = entry.get('type'), payload.get('type')
            if kind == 'session_meta':
                sid = payload.get('id') or sid
                session = sessions.setdefault(sid, new_session(sid, 'codex'))
                source = payload.get('source')
                if isinstance(source, dict) and 'subagent' in source:
                    # An approval reviewer or other helper: its prompts come from the agent it serves.
                    session['helper'] = True
                continue
            if session is None:
                sid = os.path.basename(path).split('.')[0][-36:]
                session = sessions.setdefault(sid, new_session(sid, 'codex'))
            key = (sid, entry['timestamp'], hash(line))
            if key in seen:
                continue
            seen.add(key)
            if kind == 'event_msg' and typ == 'token_count':
                info = payload.get('info') or {}
                last_total = info.get('total_token_usage') or last_total
                continue
            if not since <= when < until:
                continue
            if kind != 'response_item':
                continue
            if typ == 'message' and payload.get('role') == 'user' and not session.get('helper'):
                text = cua.text_of(payload.get('content')).strip() or ''.join(
                    p.get('text', '') for p in payload.get('content') or [] if isinstance(p, dict))
                text = text.strip()
                if not text or text.startswith(('<', '#')):
                    continue
                if session['first_prompt'] is None:
                    session['first_prompt'] = when
                session['owner'].append(when)
                session.setdefault('owner_text', []).append((when, squash(text)))
                continue
            if typ == 'message' and payload.get('role') == 'assistant' or typ == 'reasoning':
                session['times'].append(when)
                continue
            if typ in ('function_call', 'custom_tool_call'):
                session['times'].append(when)
                raw = payload.get('arguments') or payload.get('input') or ''
                raw = raw if isinstance(raw, str) else json.dumps(raw, sort_keys=True)
                if re.search(r'astrolabe(?:\.exe)?\s+(?:activate|effort\s+new)\b', raw):
                    pending[payload.get('call_id')] = '--worker' in raw
                else:
                    for effort in launched(raw):
                        session['launches'].append((when, effort))
                efforts, initiatives = refs_in(raw)
                if efforts or initiatives:
                    session['refs'].append((when, efforts, initiatives))
                if COMMIT.search(raw):
                    session['commits'].append(when)
                if 'codex' in raw:
                    SENT.append(squash(raw))
                continue
            if typ in ('function_call_output', 'custom_tool_call_output') \
                    and payload.get('call_id') in pending:
                worker = pending.pop(payload['call_id'])
                said = payload.get('output')
                said = said if isinstance(said, str) else json.dumps(said)
                for _, effort, initiative in BOUND_ANY.findall(said[:800]):
                    if effort:
                        session['efforts'].add(int(effort))
                    if initiative:
                        session['initiatives'].add(initiative)
                    session['worker'] |= worker and bool(effort)
                for effort in cua.CREATED.findall(said[:800]):
                    session['efforts'].add(int(effort))
        if session is not None and last_total:
            tally = {'fresh': (last_total.get('input_tokens') or 0) - (last_total.get('cached_input_tokens') or 0),
                     'read': last_total.get('cached_input_tokens') or 0,
                     'write': last_total.get('cache_write_input_tokens') or 0,
                     'out': last_total.get('output_tokens') or 0}
            # Copies of one thread share the same running total: keep the largest.
            if sum(tally.values()) > sum(session['tokens'][k] for k in tally):
                for k, v in tally.items():
                    session['tokens'][k] = v
    for session in sessions.values():
        session['tokens']['requests'] = 0
    return sessions


# ---------------------------------------------------------------- measures


def wait_kind(status, wait):
    text = wait.strip().lower()
    agent = text.startswith(('dispatcher', 'orchestrator', 'claude', 'codex'))
    if status == 'review':
        if text.startswith('owner'):
            return 'owner'
        if agent and 'review' in text:
            return 'dispatcher review'
        if OWNER_LOOK.search(text):
            return 'owner'
        if 'review' in text:
            return 'dispatcher review'
        if 'land' in text:
            return 'to land'
        return 'other'
    if text.startswith('owner') or OWNER_LOOK.search(text):
        return 'owner'
    if MACHINE.search(text):
        return 'machine'
    if agent:
        return 'dispatcher'
    return 'other'


def group_of(initiatives, dispatched=False):
    if not initiatives:
        return 'dispatched, no initiative' if dispatched else 'standalone'
    for name, members in GROUPS.items():
        if initiatives & members:
            return name
    return 'other initiative'


def median(values):
    return round(statistics.median(values), 2) if values else None


def summary(values):
    values = sorted(values)
    if not values:
        return {'n': 0}
    return {'n': len(values), 'median': median(values), 'p25': values[len(values) // 4],
            'p75': values[(3 * len(values)) // 4], 'max': values[-1]}


def status_at(saves, moment):
    current = None
    for save in saves:
        if save['time'] > moment:
            break
        current = save
    return current


def worker_activity(sessions):
    """{effort: sorted record times of its worker sessions}."""
    activity = collections.defaultdict(list)
    for session in sessions.values():
        if session['worker'] and len(session['efforts']) == 1:
            activity[next(iter(session['efforts']))].extend(session['times'])
    for times in activity.values():
        times.sort()
    return activity


def live_count(activity, moment):
    """Efforts with a worker record in the LIVE window up to the moment."""
    count = 0
    for times in activity.values():
        at = bisect.bisect_right(times, moment)
        if at and times[at - 1] > moment - LIVE:
            count += 1
    return count


def measure(timeline, bodies, sessions, since, until):
    efforts = {}
    for number, saves in sorted(timeline.items()):
        if number in EXCLUDED or EVAL.search(bodies.get(number, '')):
            continue
        if not any(since <= s['time'] < until for s in saves):
            continue
        efforts[number] = saves
    # Who worked on and who launched each effort.
    workers = collections.defaultdict(list)
    launches = collections.defaultdict(list)
    by_id = {}
    for session in sessions.values():
        by_id[session['id']] = session
        if session['worker'] and len(session['efforts']) == 1:
            workers[next(iter(session['efforts']))].append(session)
        for when, effort in session['launches']:
            if not (session['worker'] and effort in session['efforts']):
                launches[effort].append((when, session['id']))
    activity = worker_activity(sessions)

    def live_at(moment):
        return live_count(activity, moment)

    def open_at(moment):
        count = 0
        for saves in efforts.values():
            save = status_at(saves, moment)
            count += bool(save and save['status'] == 'active')
        return count

    # Batches: one dispatcher's launches within WAVE of each other.
    batch_of = {}
    by_dispatcher = collections.defaultdict(list)
    for effort, items in launches.items():
        if effort in efforts:
            first = min(items)
            by_dispatcher[first[1]].append((first[0], effort))
    for dispatcher, items in sorted(by_dispatcher.items()):
        items.sort()
        wave, last = [], None
        waves = []
        for when, effort in items:
            if last is not None and when - last > WAVE:
                waves.append(wave)
                wave = []
            wave.append((when, effort))
            last = when
        waves.append(wave)
        for index, wave in enumerate(waves):
            name = f'{dispatcher[:8]}#{index + 1}'
            for when, effort in wave:
                batch_of[effort] = {'batch': name, 'size': len(wave), 'dispatcher': dispatcher,
                                    'launched': when, 'earlier_waves': index}
    rows = []
    reads = []
    for number, saves in efforts.items():
        inits = {s['initiative'] for s in saves if s['initiative'] and since <= s['time'] < until}
        mine = workers.get(number, [])
        worker_ids = {s['id'] for s in mine}
        provider = sorted({s['provider'] for s in mine}) or sorted(
            {s['saved_by'].split('·')[-1].strip() for s in saves if '·' in s['saved_by']})[:1] or ['unknown']
        machines = sorted({s['saved_by'].split('·')[0].strip() for s in saves
                           if since <= s['time'] < until and s['saved_by']})
        start = next((s['time'] for s in saves if since <= s['time'] < until and
                      (s['status'] == 'active' or 'worker bound' in s['subject'])), None)
        if start is None:
            start = next(s['time'] for s in saves if since <= s['time'] < until)
        done = next((s['time'] for s in saves if s['status'] in ('done', 'abandoned')
                     and s['time'] >= start), None)
        final = saves[-1]['status']
        # Time per status and wait, from each save to the next, inside the window.
        spans = collections.Counter()
        returns = 0
        first_review = None
        for here, after in zip(saves, saves[1:] + [None]):
            begin = max(here['time'], since)
            end = min(after['time'] if after else until, until)
            if end <= begin:
                continue
            if here['status'] == 'review':
                first_review = first_review or here['time']
                spans['review: ' + wait_kind('review', here['wait'])] += (end - begin).total_seconds()
            elif here['status'] == 'blocked':
                spans['blocked: ' + wait_kind('blocked', here['wait'])] += (end - begin).total_seconds()
            elif here['status'] == 'active':
                spans['active'] += (end - begin).total_seconds()
            if after and here['status'] == 'review' and after['status'] in ('active', 'blocked'):
                returns += 1
        for save in saves:
            if save['status'] == 'review' and first_review is None and save['time'] >= since:
                first_review = save['time']
        fix_commits = sum(1 for s in mine for c in s['commits'] if first_review and c > first_review)
        tokens = collections.Counter()
        owner = 0
        for session in sessions.values():
            if session['efforts'] == {number} and not session['initiatives']:
                tokens.update(session['tokens'])
                owner += len([t for t in session['owner'] if t != session['first_prompt']
                              or session['id'] not in worker_ids])
        dispatchers = sorted({d for _, d in launches.get(number, [])})
        dispatchers += sorted(s['id'] for s in sessions.values()
                              if s['initiatives'] & inits and s['id'] not in dispatchers
                              and s['id'] not in worker_ids)
        review_spans = []
        for here, after in zip(saves, saves[1:]):
            if here['status'] != 'review' or here['time'] < since or after['status'] == 'review':
                continue
            # The span runs to the next save that leaves review.
            close = next((s for s in saves if s['time'] > here['time'] and s['status'] != 'review'), None)
            if close is None or close is not after:
                continue
            opened = max((s['time'] for s in saves if s['time'] <= here['time'] and s['status'] != 'review'),
                         default=here['time'])
            opened = next(s['time'] for s in saves if s['time'] > opened and s['status'] == 'review')
            if close['time'] - opened < dt.timedelta(hours=1):
                continue
            asked = control = None
            middle = opened + (close['time'] - opened) / 2
            for did in dispatchers or sorted(x['id'] for x in sessions.values() if number in x['efforts']):
                d = by_id.get(did)
                if d and d['times'] and d['times'][0] <= close['time']:
                    asked = bool(asked) or any(close['time'] - dt.timedelta(hours=1) <= t <= close['time']
                                               for t in d['owner'])
                    # The same test at the span's middle: how often an owner message is near by chance.
                    control = bool(control) or any(middle - dt.timedelta(hours=1) <= t <= middle
                                                   for t in d['owner'])
            review_spans.append({'hours': hours(close['time'] - opened), 'kind': wait_kind('review', here['wait']),
                                 'closed_to': close['status'], 'owner_message_hour_before': asked,
                                 'owner_message_hour_before_middle': control,
                                 'opened': iso(opened), 'closed': iso(close['time']),
                                 'closed_by': close['session'], 'dispatchers': dispatchers})
        batch = batch_of.get(number)
        group = group_of(inits, bool(mine or batch))
        if not inits and batch:
            shape = 'independent' if batch['size'] > 1 else 'alone'
        elif not inits:
            shape = 'standalone'
        elif batch is None:
            shape = 'no launch seen'
        elif batch['size'] > 1:
            shape = 'independent'
        elif batch['earlier_waves']:
            shape = 'sequential'
        else:
            shape = 'alone, first'
        end = done or until
        lives = [live_at(start + i * LIVE) for i in range(int((end - start) / LIVE) + 1)] + [live_at(end)]
        # Handoff saves and the dispatcher's first read of each.
        previous = None
        for save in saves:
            handoff = (save['session'] in worker_ids and since <= save['time'] < until and
                       (save['status'] in ('review', 'blocked', 'done', 'abandoned') or
                        save['wait'].lower().startswith('dispatcher')))
            changed = previous is None or (save['status'], save['wait']) != (previous['status'], previous['wait'])
            previous = save
            if not handoff or not changed:
                continue
            moment = save['time']
            best = note = None
            busy = False
            seen_dispatcher = False
            for did in dispatchers:
                d = by_id.get(did)
                if not d or not d['times']:
                    continue
                if d['times'][-1] < moment:
                    continue
                seen_dispatcher = True
                at = bisect.bisect_left(d['times'], moment)
                busy |= bool(at and d['times'][at - 1] > moment - BUSY)
                tasks = {t for t, e in d['bg_tasks'].items() if e == number}
                for when, ids, notice_tasks in d['notices']:
                    if when >= moment and (ids & worker_ids or tasks & set(notice_tasks)):
                        best = when if best is None else min(best, when)
                        break
                for when, refs, initiatives in d['refs']:
                    if when >= moment and (number in refs or initiatives & (inits | {'*'})):
                        note = when if note is None else min(note, when)
                        break
            first = min([t for t in (best, note) if t], default=None)
            reads.append({
                'effort': number, 'group': group, 'shape': shape, 'status': save['status'],
                'wait': wait_kind(save['status'], save['wait']), 'saved': iso(moment),
                'dispatcher_seen': seen_dispatcher, 'busy': busy,
                'first_read_min': minutes(first - moment) if first else None,
                'note_read_min': minutes(note - moment) if note else None,
                'read_at': iso(first), 'read_via': None if first is None else
                ('notice' if first == best else 'tool call'), 'saved_by': save['session'],
                'worker': '+'.join(sorted({s['provider'] for s in mine})) or 'unknown',
                'dispatchers': dispatchers,
                'live_workers': live_at(moment), 'open_efforts': open_at(moment)})
        rows.append({
            'effort': number, 'group': group, 'shape': shape,
            'batch': batch['batch'] if batch else f'standalone-{number}',
            'repo': saves[-1]['repo'], 'provider': '+'.join(provider), 'machines': machines,
            'status': final, 'started': iso(start), 'ended': iso(done),
            'hours_to_end' if done else 'hours_open': hours(end - start),
            'active_hours': round(spans['active'] / 3600, 2),
            'review_hours': {k[8:]: round(v / 3600, 2) for k, v in sorted(spans.items()) if k.startswith('review')},
            'blocked_hours': {k[9:]: round(v / 3600, 2) for k, v in sorted(spans.items()) if k.startswith('blocked')},
            'long_reviews': review_spans,
            'returns_from_review': returns, 'fix_commits_after_review': fix_commits if mine else None,
            'worker_sessions': len(mine), 'tokens': dict(sorted(tokens.items())),
            'owner_messages': owner if any(s['efforts'] == {number} for s in sessions.values()) else None,
            'live_workers_mean': round(statistics.mean(lives), 2) if lives else None,
            'live_workers_max': max(lives) if lives else None})
    return rows, reads, launches


def shared_tokens(sessions, launches):
    shared = collections.defaultdict(lambda: {'sessions': 0, 'tokens': collections.Counter(),
                                              'owner_messages': 0, 'launched': set()})
    for session in sessions.values():
        if session['initiatives'] or len(session['efforts']) > 1:
            key = ', '.join(sorted(session['initiatives'])) or 'several efforts'
            bucket = shared[key]
            bucket['sessions'] += 1
            bucket['tokens'].update(session['tokens'])
            bucket['owner_messages'] += len(session['owner'])
            bucket['launched'] |= {e for _, e in session['launches']}
        elif session.get('helper'):
            bucket = shared['codex helpers (approval reviews)']
            bucket['sessions'] += 1
            bucket['tokens'].update(session['tokens'])
        elif not session['efforts']:
            bucket = shared['unbound']
            bucket['sessions'] += 1
            bucket['tokens'].update(session['tokens'])
            bucket['owner_messages'] += len(session['owner'])
    out = {}
    for key, bucket in sorted(shared.items()):
        total = sum(bucket['tokens'][k] for k in ('fresh', 'write', 'read', 'out'))
        launched_n = len(bucket['launched'])
        out[key] = {'sessions': bucket['sessions'], 'tokens': dict(sorted(bucket['tokens'].items())),
                    'total': total, 'owner_messages': bucket['owner_messages'],
                    'efforts_launched': launched_n,
                    'total_per_launched_effort': round(total / launched_n) if launched_n else None}
    return out


def aggregate(rows, reads):
    groups = collections.defaultdict(list)
    for row in rows:
        groups[(row['group'], row['shape'], row['provider'])].append(row)
    out = []
    for (group, shape, provider), items in sorted(groups.items()):
        finished = [r['hours_to_end'] for r in items if 'hours_to_end' in r]
        total = lambda r: sum(r['tokens'].get(k, 0) for k in ('fresh', 'write', 'read', 'out'))  # noqa: E731
        item_reads = [x for x in reads if (x['group'], x['shape']) == (group, shape)
                      and x['effort'] in {r['effort'] for r in items}]
        observed = [x['first_read_min'] for x in item_reads if x['first_read_min'] is not None]
        out.append({
            'group': group, 'shape': shape, 'provider': provider, 'efforts': len(items),
            'batches': len({r['batch'] for r in items}),
            'finished': len(finished), 'open': len(items) - len(finished),
            'hours_to_end': summary(finished),
            'review_hours': {k: round(sum(r['review_hours'].get(k, 0) for r in items), 1)
                             for k in ('dispatcher review', 'to land', 'owner', 'other')},
            'blocked_hours': {k: round(sum(r['blocked_hours'].get(k, 0) for r in items), 1)
                              for k in ('machine', 'owner', 'dispatcher', 'other')},
            'returns_from_review': sum(r['returns_from_review'] for r in items),
            'fix_commits_after_review': sum(r['fix_commits_after_review'] or 0 for r in items),
            'fix_commits_unknown': sum(r['fix_commits_after_review'] is None for r in items),
            'handoff_saves': len(item_reads), 'reads_observed': len(observed),
            'save_to_first_read_min': summary(observed),
            'tokens_per_effort': summary([total(r) for r in items if r['tokens']]),
            'tokens_unknown': sum(not r['tokens'] for r in items),
            'owner_messages': sum(r['owner_messages'] or 0 for r in items),
            'owner_messages_unknown': sum(r['owner_messages'] is None for r in items),
            'live_workers_mean': median([r['live_workers_mean'] for r in items if r['live_workers_mean'] is not None])})
    return out


def by_live(reads):
    """Save-to-read gaps by live workers, with machine and owner waits set aside."""
    bands = ((0, 1), (2, 3), (4, 5), (6, 99))
    plain = [x for x in reads if x['wait'] not in ('machine', 'owner') and x['dispatcher_seen']]
    out = {}
    for view, key, keep in (('first read', 'first_read_min', lambda x: True),
                            ('first read, dispatcher busy', 'first_read_min', lambda x: x['busy']),
                            ('first read, dispatcher idle', 'first_read_min', lambda x: not x['busy']),
                            ('note read', 'note_read_min', lambda x: True)):
        rows = []
        items = [x for x in plain if keep(x)]
        for low, high in bands:
            band = [x for x in items if low <= x['live_workers'] <= high]
            gaps = [x[key] for x in band if x[key] is not None]
            rows.append({'live_workers': f'{low}-{high}' if high < 99 else f'{low}+',
                         'saves': len(band), 'read': len(gaps), 'gap_min': summary(gaps)})
        pairs = [(x['live_workers'], x[key]) for x in items if x[key] is not None]
        open_pairs = [(x['open_efforts'], x[key]) for x in items if x[key] is not None]
        out[view] = {'bands': rows, 'pairs': len(pairs), 'spearman_live': spearman(pairs),
                     'spearman_open_efforts': spearman(open_pairs)}
    out['set aside'] = {'machine or owner wait': sum(x['wait'] in ('machine', 'owner') for x in reads),
                        'no dispatcher transcript': sum(not x['dispatcher_seen'] for x in reads)}
    return out


def where_time_goes(rows):
    """Per group, medians and totals over finished efforts of each part of the time."""
    out = {}
    groups = collections.defaultdict(list)
    for row in rows:
        if 'hours_to_end' in row:
            groups[row['group']].append(row)
    parts = (('active', lambda r: r['active_hours']),
             ('review: dispatcher', lambda r: r['review_hours'].get('dispatcher review', 0)),
             ('review: to land', lambda r: r['review_hours'].get('to land', 0)),
             ('review: owner', lambda r: r['review_hours'].get('owner', 0)),
             ('review: other', lambda r: r['review_hours'].get('other', 0)),
             ('blocked: machine', lambda r: r['blocked_hours'].get('machine', 0)),
             ('blocked: owner', lambda r: r['blocked_hours'].get('owner', 0)),
             ('blocked: dispatcher or other', lambda r: r['blocked_hours'].get('dispatcher', 0)
              + r['blocked_hours'].get('other', 0)))
    for group, items in sorted(groups.items()):
        out[group] = {'finished': len(items), 'hours_to_end': summary([r['hours_to_end'] for r in items])}
        spans = [x for r in items for x in r['long_reviews']]
        out[group]['reviews over an hour'] = {
            'count': len(spans), 'hours': round(sum(x['hours'] for x in spans), 1),
            'owner message in the hour before it closed': sum(x['owner_message_hour_before'] is True for x in spans),
            'no owner message': sum(x['owner_message_hour_before'] is False for x in spans),
            'no dispatcher transcript': sum(x['owner_message_hour_before'] is None for x in spans),
            'hours with owner message': round(sum(x['hours'] for x in spans if x['owner_message_hour_before']), 1),
            'control: owner message in the hour before its middle': sum(
                x['owner_message_hour_before_middle'] is True for x in spans)}
        for name, get in parts:
            values = [get(r) for r in items]
            out[group][name] = {'total': round(sum(values), 1), 'median': median(values),
                                'efforts_with_any': sum(v > 0 for v in values)}
    return out


def spearman(pairs):
    if len(pairs) < 3:
        return None

    def ranks(values):
        order = sorted(range(len(values)), key=lambda i: values[i])
        result = [0.0] * len(values)
        i = 0
        while i < len(order):
            j = i
            while j + 1 < len(order) and values[order[j + 1]] == values[order[i]]:
                j += 1
            for k in range(i, j + 1):
                result[order[k]] = (i + j) / 2
            i = j + 1
        return result
    xs, ys = ranks([p[0] for p in pairs]), ranks([p[1] for p in pairs])
    mx, my = statistics.mean(xs), statistics.mean(ys)
    num = sum((a - mx) * (b - my) for a, b in zip(xs, ys))
    den = (sum((a - mx) ** 2 for a in xs) * sum((b - my) ** 2 for b in ys)) ** 0.5
    return round(num / den, 3) if den else None


def coverage(rows, reads, sessions, since, until):
    pc = [r['effort'] for r in rows if any('pc' in m.lower() or 'windows' in m.lower() for m in r['machines'])]
    firsts = sorted(min(s['times']) for s in sessions.values() if s['times'])
    by_provider = collections.Counter(s['provider'] for s in sessions.values() if s['times'])
    earliest = {p: iso(min(min(s['times']) for s in sessions.values() if s['provider'] == p and s['times']))
                for p in by_provider}
    return {
        'window': {'since': iso(since), 'until': iso(until)},
        'sessions_with_records': dict(sorted(by_provider.items())),
        'earliest_record': earliest, 'first_session_start': iso(firsts[0]) if firsts else None,
        'efforts': len(rows), 'efforts_saved_from_another_machine': len(pc),
        'efforts_with_no_worker_transcript': sum(r['worker_sessions'] == 0 for r in rows),
        'handoff_saves': len(reads),
        'handoff_saves_no_dispatcher_transcript': sum(not x['dispatcher_seen'] for x in reads),
        'handoff_saves_not_read': sum(x['dispatcher_seen'] and x['first_read_min'] is None for x in reads)}


def main():
    parser = argparse.ArgumentParser(description=__doc__.split('\n\n')[0])
    parser.add_argument('frozen', help='the frozen folder')
    parser.add_argument('--notes-commit', required=True)
    parser.add_argument('--since', required=True, help='ISO time, start of the window')
    parser.add_argument('--until', help='ISO time, end of the window (default: the notes commit)')
    parser.add_argument('--group', action='append', default=[], metavar='NAME=SLUG,SLUG',
                        help='report these initiatives apart under NAME; repeat for more groups')
    parser.add_argument('--exclude', default='', metavar='N-M,N',
                        help='effort numbers to leave out, such as eval filings')
    parser.add_argument('--efforts', help='only print these efforts, comma separated')
    parser.add_argument('--live-at', help='only print live workers at these ISO times, comma separated')
    args = parser.parse_args()
    for spec in args.group:
        name, _, slugs = spec.partition('=')
        GROUPS[name] = set(slugs.split(','))
    for part in filter(None, args.exclude.split(',')):
        low, _, high = part.partition('-')
        EXCLUDED.update(range(int(low), int(high or low) + 1))
    notes = os.path.join(args.frozen, 'notes.git')
    since = utc(args.since)
    until = utc(args.until) if args.until else utc(git(notes, 'show', '-s', '--format=%cI', args.notes_commit).strip())
    timeline, bodies = notes_timeline(notes, args.notes_commit, since)
    codex_roots = sorted(os.path.join(args.frozen, d) for d in os.listdir(args.frozen) if d.startswith('codex-'))
    sessions = read_claude(os.path.join(args.frozen, 'claude-projects'), since, until)
    sessions.update(read_codex(codex_roots, since, until))
    for session in sessions.values():
        session['times'].sort()
        drop_sent(session)
    if args.live_at:
        activity = worker_activity(sessions)
        report = {}
        for stamp in args.live_at.split(','):
            moment = utc(stamp)
            report[iso(moment)] = sorted(e for e, times in activity.items()
                                         if live_count({e: times}, moment))
        json.dump(report, sys.stdout, indent=1, sort_keys=True)
        sys.stdout.write('\n')
        return
    rows, reads, launches = measure(timeline, bodies, sessions, since, until)
    if args.efforts:
        wanted = {int(n) for n in args.efforts.split(',')}
        report = {'efforts': [r for r in rows if r['effort'] in wanted],
                  'reads': [x for x in reads if x['effort'] in wanted]}
    else:
        report = {'coverage': coverage(rows, reads, sessions, since, until),
                  'batches': aggregate(rows, reads), 'waits_by_live_workers': by_live(reads),
                  'where_time_goes': where_time_goes(rows),
                  'shared_tokens': shared_tokens(sessions, launches), 'efforts': rows, 'reads': reads}
    json.dump(report, sys.stdout, indent=1, sort_keys=True)
    sys.stdout.write('\n')


if __name__ == '__main__':
    main()
