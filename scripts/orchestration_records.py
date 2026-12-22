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
UUID = r'[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}'
SESSION_ID = re.compile(rf'\b({UUID})\b')
LOCAL_ID = re.compile(rf'\b(local_{UUID})\b')
# The app's notices: a session this one started finished a turn, or sent a message.
FINISHED = re.compile(rf'\((local_{UUID})\) finished a turn')
FINISHED_SESSION = re.compile(rf'\((local_{UUID})\) finished a turn[^<]{{0,160}}?\. Its Claude Code session is ({UUID})')
FROM_SESSION = re.compile(rf'<cross-session-message from="(local_{UUID})"')
TASK_ID = re.compile(r'running in background with ID: (\w+)')
NOTICE_TASK = re.compile(r'<task-notification>\s*<task-id>(\w+)</task-id>')
SEND_TOOLS = ('SendMessage', 'send_message', 'start_session', 'create_thread')
# A tool call reading a background task's output names the task.
TASK_REF = re.compile(r'tasks/(\w+)\.output|"(?:task_id|bash_id|shell_id)": "(\w+)"')
TO_EFFORT = re.compile(r'^\s*(\d{3,4})\b')
MACHINE = re.compile(r'\b(pc|deck|decks|mac|lock|queue|run|runs|headed|machine|worktree|oled|lcd)\b', re.I)
OWNER_LOOK = re.compile(r"\bowner(?:'s)?\s+(?:look|play|pick|review|verdict|yes)", re.I)
EVAL = re.compile(r'eval filed this|filed by an eval|eval run filed', re.I)
# Set from the command line: named groups of initiatives, efforts left out, and which
# sessions count as an effort's dispatcher ('record': the one of record at each save;
# 'any': the earliest match across every launcher and initiative session, the old rule).
GROUPS = {}
EXCLUDED = set()
RULE = {'dispatcher': 'record'}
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
    return {'id': sid, 'provider': provider, 'times': [], 'heard': [], 'efforts': set(),
            'initiatives': set(), 'worker': False, 'launches': [], 'sends': [], 'refs': [], 'looks': [],
            'notices': [], 'owner': [], 'commits': [], 'tokens': collections.Counter(),
            'first_prompt': None, 'bg_tasks': {}, 'parent': None}


# Every sending command seen: (sender session, recipients or None when unknown, squashed text).
SENT = []
# The app's local ids for Claude sessions, from its notices: {local id: transcript session id}.
LOCAL = {}


def resolve_sends(sessions):
    """Turn app local ids in each send's recipients into transcript session ids."""
    def resolve(to):
        return None if to is None else frozenset(LOCAL.get(x, x) for x in to)
    SENT[:] = [(sender, resolve(to), text) for sender, to, text in SENT]
    for session in sessions.values():
        session['sends'] = [(when, resolve(to)) for when, to in session['sends']]


def drop_sent(session):
    """A user message that another session's command sent is that session's, not the owner's."""
    for when, text in session.pop('owner_text', []):
        key = text[:60]
        mine = {session['id']} | {f'effort:{e}' for e in session['efforts']}
        if len(key) >= 20 and any(sender != session['id'] and (to is None or to & mine)
                                  and key in sent for sender, to, sent in SENT):
            session['owner'].remove(when)
            session['dropped_as_sent'] = session.get('dropped_as_sent', 0) + 1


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


def notice_text(entry):
    """The text the app put in a user record: plain and text parts only. A tool result can
    quote a notice (a transcript read back, say) without being one."""
    content = (entry.get('message') or {}).get('content')
    if isinstance(content, list):
        return ''.join(p.get('text') or '' for p in content
                       if isinstance(p, dict) and p.get('type') == 'text')
    return content if isinstance(content, str) else ''


def targets(data, raw):
    """Who a sending call is addressed to: app local ids, transcript or thread ids, or
    'effort:N' for a name that starts with an effort number. None when it doesn't say."""
    to = data.get('to') or data.get('session_id') or data.get('sessionId')
    found = set()
    if isinstance(to, str):
        found |= set(LOCAL_ID.findall(to)) | set(SESSION_ID.findall(to))
        number = TO_EFFORT.match(to)
        if number:
            found.add(f'effort:{int(number[1])}')
    resumed = re.search(rf'codex(?:\.exe)?\s+exec\s+resume\s+({UUID})', raw)
    if resumed:
        found.add(resumed[1])
    return found or None


def read_claude(root, since, until):
    """Claude sessions keyed by each record's own sessionId, subagents folded into it.

    A resumed or forked transcript copies earlier records with their uuid and original
    sessionId: each record counts once, for the session that wrote it. A file's own
    new records go to its new session, whose parent is the session it copied from."""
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
        file_sid = rel[-3] if sub else rel[-1][:-6]
        pending = {}
        copied_from = collections.Counter()
        with open(path, encoding='utf-8', errors='replace') as lines:
            for line in lines:
                if '"type":"assistant"' not in line and '"type":"user"' not in line:
                    continue
                try:
                    entry = json.loads(line)
                    when = utc(entry['timestamp'])
                except (ValueError, KeyError, TypeError, AttributeError):
                    continue
                sid = entry.get('sessionId') or file_sid
                if sid != file_sid and not sub:
                    copied_from[sid] += 1
                session = sessions.setdefault(sid, new_session(sid, 'claude'))
                key = entry.get('uuid')
                copied = key is not None and key in seen_records
                if key is not None:
                    seen_records.add(key)
                kind = entry.get('type')
                message = entry.get('message') or {}
                content = message.get('content')
                outside = not since <= when < until
                if kind == 'user':
                    for part in content if isinstance(content, list) else ():
                        if isinstance(part, dict) and part.get('tool_use_id') in pending:
                            what, worker = pending.pop(part['tool_use_id'])
                            said = cua.text_of(part.get('content'))
                            if what == 'bind' and not sub and not copied:
                                for _, effort, initiative in BOUND_ANY.findall(said[:600]):
                                    if effort:
                                        session['efforts'].add(int(effort))
                                    if initiative:
                                        session['initiatives'].add(initiative)
                                    session['worker'] |= worker and bool(effort)
                                for effort in cua.CREATED.findall(said):
                                    session['efforts'].add(int(effort))
                            if what[0] == 'task' and not copied:
                                task = TASK_ID.search(said)
                                if task:
                                    session['bg_tasks'][task[1]] = what[1:]
                    if sub or copied:
                        continue
                    text = notice_text(entry)
                    for local, cc in FINISHED_SESSION.findall(text):
                        LOCAL.setdefault(local, cc)
                    if outside:
                        continue
                    session['heard'].append(when)
                    said = owner_text(entry)
                    if said is not None:
                        if session['first_prompt'] is None:
                            session['first_prompt'] = when
                        session['owner'].append(when)
                        session.setdefault('owner_text', []).append((when, squash(said)))
                    elif text:
                        named = {cc for _, cc in FINISHED_SESSION.findall(text)}
                        locals_ = set(FINISHED.findall(text)) | set(FROM_SESSION.findall(text))
                        tasks = NOTICE_TASK.findall(text)
                        if named or locals_ or tasks:
                            session['notices'].append((when, named, locals_, tasks))
                        if session['first_prompt'] is None and not entry.get('isMeta'):
                            session['first_prompt'] = when
                    continue
                if copied:
                    continue
                if not outside:
                    session['times'].append(when)
                for part in content if isinstance(content, list) else ():
                    if not isinstance(part, dict) or part.get('type') != 'tool_use':
                        continue
                    data = part.get('input') or {}
                    raw = json.dumps(data, sort_keys=True)
                    command = data.get('command') if isinstance(data.get('command'), str) else ''
                    if SELF_ACTIVATE.match(command):
                        pending[part.get('id')] = ('bind', '--worker' in command)
                    if outside:
                        continue
                    efforts, initiatives = refs_in(raw)
                    ids = set(SESSION_ID.findall(raw)) - {sid}
                    if not sub and not SELF_ACTIVATE.match(command):
                        for effort in launched(raw):
                            session['launches'].append((when, effort))
                        if launched(raw) or data.get('run_in_background'):
                            # A background task remembers which efforts and sessions it was started for.
                            pending[part.get('id')] = (('task', efforts | launched(raw), ids), False)
                    if efforts or initiatives:
                        session['refs'].append((when, efforts, initiatives))
                    tasks = {a or b for a, b in TASK_REF.findall(raw)}
                    if ids or tasks:
                        session['looks'].append((when, ids, tasks))
                    if command and COMMIT.search(command):
                        session['commits'].append(when)
                    name = part.get('name') or ''
                    if name.endswith(SEND_TOOLS) or 'codex' in raw:
                        to = targets(data, raw)
                        SENT.append((sid, to, squash(raw)))
                        if to and not sub:
                            session['sends'].append((when, to))
                usage = message.get('usage')
                rid = message.get('id') or key
                if outside or not usage or message.get('model') in (None, '<synthetic>'):
                    continue
                # A response is logged once per content block; the last line has the final usage.
                owner_of = requests.setdefault(rid, sid)
                if owner_of == sid:
                    session.setdefault('rows', {})[rid] = {
                        'fresh': usage.get('input_tokens') or 0,
                        'write': usage.get('cache_creation_input_tokens') or 0,
                        'read': usage.get('cache_read_input_tokens') or 0,
                        'out': usage.get('output_tokens') or 0}
        if copied_from and not sub:
            own = sessions.setdefault(file_sid, new_session(file_sid, 'claude'))
            own['parent'] = own['parent'] or copied_from.most_common(1)[0][0]
    for session in sessions.values():
        rows = session.pop('rows', {})
        for row in rows.values():
            session['tokens'].update(row)
        session['tokens']['requests'] = len(rows)
    # A fork or resume that never bound itself carries on its parent's binding.
    for session in sorted(sessions.values(), key=lambda s: s['id']):
        parent = sessions.get(session['parent'])
        if parent and not session['efforts'] and not session['initiatives']:
            session['efforts'] = set(parent['efforts'])
            session['initiatives'] = set(parent['initiatives'])
            session['worker'] = parent['worker']
            session['inherited'] = True
    return sessions


# A string literal in a Codex script, with the key it's the value of, if any.
JS_STRING = re.compile(r'''(?:(\w+)\s*:\s*)?(["'`])((?:\\.|(?!\2).)*)\2''', re.S)
TEXT_KEYS = ('prompt', 'message', 'text', 'input', 'content')


def own_commands(raw):
    """The shell commands a Codex tool call runs itself: a shell call's command, or the
    string literals a scripted call hands to exec_command or a helper. Not the text of a
    prompt or message it sends."""
    try:
        data = json.loads(raw)
    except ValueError:
        return [text for key, _, text in JS_STRING.findall(raw) if key not in TEXT_KEYS]
    if not isinstance(data, dict):
        return []
    command = data.get('cmd') or data.get('command') or ''
    if isinstance(command, list):
        # ["bash", "-lc", "astrolabe activate ..."]: the script is the last part.
        command = command[-1] if command else ''
    return [command] if isinstance(command, str) else []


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
    # By the rollout's name, which starts with the thread's start time, so a parent is read
    # before a fork of it whichever folder each sits in; then by path.
    files = sorted((os.path.join(folder, name) for root in roots for folder, _, names in os.walk(root)
                    for name in names if name.endswith(('.jsonl', '.jsonl.zst'))),
                   key=lambda path: (os.path.basename(path), path))
    token_owner = {}
    for path in files:
        sid = None
        session = None
        pending = {}
        # The running total at the window's start and at its end: the window gets the difference.
        opening = last_total = None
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
            if kind == 'event_msg' and typ == 'token_count':
                total = (payload.get('info') or {}).get('total_token_usage')
                first = token_owner.setdefault((entry['timestamp'], hash(line)), sid)
                if total and first != sid and when < until:
                    # A fork's copy of its parent's running total: its balance, not its use.
                    opening = total
                    session['forked_from'] = first
                elif total and when < since:
                    opening = total
                elif total and when < until:
                    last_total = total
                continue
            # The thread id is left out, so a record copied into another thread counts once.
            key = (entry['timestamp'], hash(line))
            if key in seen:
                continue
            seen.add(key)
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
                session['heard'].append(when)
                session.setdefault('owner_text', []).append((when, squash(text)))
                continue
            if typ == 'message' and payload.get('role') == 'user':
                session['heard'].append(when)
                continue
            if typ == 'message' and payload.get('role') == 'assistant' or typ == 'reasoning':
                session['times'].append(when)
                continue
            if typ in ('function_call', 'custom_tool_call'):
                session['times'].append(when)
                raw = payload.get('arguments') or payload.get('input') or ''
                raw = raw if isinstance(raw, str) else json.dumps(raw, sort_keys=True)
                binds = [c for c in own_commands(raw) if SELF_ACTIVATE.match(c)]
                # Only the call's own command can bind this session. Activate text inside a
                # session start, a message or a shell that starts another agent is a launch.
                if binds and not (payload.get('name') or '').endswith(SEND_TOOLS):
                    pending[payload.get('call_id')] = any('--worker' in c for c in binds)
                else:
                    for effort in launched(raw):
                        session['launches'].append((when, effort))
                efforts, initiatives = refs_in(raw)
                if efforts or initiatives:
                    session['refs'].append((when, efforts, initiatives))
                ids = set(SESSION_ID.findall(raw)) - {sid}
                if ids:
                    session['looks'].append((when, ids, set()))
                if COMMIT.search(raw):
                    session['commits'].append(when)
                if 'codex' in raw or (payload.get('name') or '').endswith(SEND_TOOLS):
                    try:
                        data = json.loads(raw)
                    except ValueError:
                        data = {}
                    to = targets(data if isinstance(data, dict) else {}, raw)
                    SENT.append((sid, to, squash(raw)))
                    if to:
                        session['sends'].append((when, to))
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
            def tally_of(total):
                total = total or {}
                return {'fresh': (total.get('input_tokens') or 0) - (total.get('cached_input_tokens') or 0),
                        'read': total.get('cached_input_tokens') or 0,
                        'write': total.get('cache_write_input_tokens') or 0,
                        'out': total.get('output_tokens') or 0}
            before = tally_of(opening)
            tally = {k: v - before[k] for k, v in tally_of(last_total).items()}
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
    """{worker session id: sorted record times}: one line per worker session, however many
    efforts it's bound to, and two workers on one effort count twice."""
    return {s['id']: sorted(s['times']) for s in sessions.values()
            if s['worker'] and s['efforts'] and not s.get('helper') and s['times']}


def live_count(activity, moment):
    """Worker sessions with a record in the LIVE window up to the moment."""
    count = 0
    for times in activity.values():
        at = bisect.bisect_right(times, moment)
        if at and times[at - 1] > moment - LIVE:
            count += 1
    return count


def opening_save(saves, here):
    """The save that opened the review `here` belongs to: the first review save after the
    last save that wasn't review. None when the history starts in review, as it can when the
    lookback cuts it."""
    at = next(i for i, s in enumerate(saves) if s is here)
    # Walk back by commit order, since two saves can share a second.
    while at > 0 and saves[at - 1]['status'] == 'review':
        at -= 1
    return saves[at] if at > 0 else None


def review_opened(saves, here):
    """When the review that `here` belongs to began, or None when that isn't known."""
    opening = opening_save(saves, here)
    return opening['time'] if opening else None


def measure(timeline, bodies, sessions, since, until):
    efforts = {}
    for number, saves in sorted(timeline.items()):
        if number in EXCLUDED or EVAL.search(bodies.get(number, '')):
            continue
        # Nothing after the window's end is known yet: trim before working anything out.
        saves = [s for s in saves if s['time'] < until]
        if not any(since <= s['time'] < until for s in saves):
            continue
        efforts[number] = saves
    # Who worked on and who launched or messaged each effort.
    workers = collections.defaultdict(list)
    launches = collections.defaultdict(list)
    contacts = collections.defaultdict(list)
    by_id = {}
    for session in sessions.values():
        by_id[session['id']] = session
    for session in sorted(sessions.values(), key=lambda s: s['id']):
        if session['worker'] and not session.get('helper'):
            for effort in session['efforts']:
                workers[effort].append(session)
        for when, effort in session['launches']:
            if not (session['worker'] and effort in session['efforts']):
                launches[effort].append((when, session['id']))
                contacts[effort].append((when, session['id']))
        if session['worker']:
            continue
        for when, to in session['sends']:
            reached = set()
            for target in to:
                if target.startswith('effort:'):
                    reached.add(int(target[7:]))
                elif target in by_id and by_id[target]['worker']:
                    reached |= by_id[target]['efforts']
            for effort in reached:
                contacts[effort].append((when, session['id']))
    for items in contacts.values():
        items.sort()
    activity = worker_activity(sessions)

    def live_at(moment):
        return live_count(activity, moment)

    def open_at(moment):
        count = 0
        for saves in efforts.values():
            save = status_at(saves, moment)
            count += bool(save and save['status'] == 'active')
        return count

    def candidates(number, inits, worker_ids):
        """The old rule: every launcher, then every other session bound to the initiative."""
        found = sorted({d for _, d in launches.get(number, [])})
        found += sorted(s['id'] for s in sessions.values()
                        if s['initiatives'] & inits and s['id'] not in found
                        and s['id'] not in worker_ids)
        return found

    def dispatcher_at(number, inits, worker_ids, moment):
        """The dispatcher of record at a moment: whoever last launched or messaged the
        effort's worker by then. With none seen, the initiative session last active by then."""
        if RULE['dispatcher'] == 'any':
            return candidates(number, inits, worker_ids)
        before = [d for when, d in contacts.get(number, []) if when <= moment]
        if before:
            return [before[-1]]
        active = [(s['all'][bisect.bisect_right(s['all'], moment) - 1], s['id']) for s in sessions.values()
                  if s['initiatives'] & inits and s['id'] not in worker_ids and not s['worker']
                  and s['all'] and s['all'][0] <= moment]
        return [max(active)[1]] if active else []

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
                                    'launched': when, 'members': [e for _, e in wave]}

    def earlier_milestone(number, inits, moment):
        """Another effort had reached review or done before the moment, saved under one of
        this effort's initiatives."""
        return any(other != number and any(s['status'] in ('review', 'done') and s['time'] < moment
                                           and s['initiative'] in inits for s in saves)
                   for other, saves in timeline.items() if other not in EXCLUDED)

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
        review_spans = []
        unknown_starts = 0
        for here, after in zip(saves, saves[1:]):
            if here['status'] != 'review' or here['time'] < since or after['status'] == 'review':
                continue
            # The span runs to the next save, which leaves review.
            close = after
            opened = review_opened(saves, here)
            if opened is None:
                unknown_starts += 1
                continue
            if close['time'] - opened < dt.timedelta(hours=1):
                continue
            asked = control = None
            middle = opened + (close['time'] - opened) / 2
            holders = dispatcher_at(number, inits, worker_ids, opened)
            if RULE['dispatcher'] == 'record' and not holders and not inits:
                # A standalone review is held by the session that saved it into review.
                opening = opening_save(saves, here)
                holders = [opening['session']] if opening['session'] else []
            if RULE['dispatcher'] == 'any' and not holders:
                holders = sorted(x['id'] for x in sessions.values() if number in x['efforts'])
            for did in holders:
                d = by_id.get(did)
                if d and d['all'] and d['all'][0] <= close['time']:
                    asked = bool(asked) or any(close['time'] - dt.timedelta(hours=1) <= t <= close['time']
                                               for t in d['owner'])
                    # The same test at the span's middle: how often an owner message is near by chance.
                    control = bool(control) or any(middle - dt.timedelta(hours=1) <= t <= middle
                                                   for t in d['owner'])
            review_spans.append({'hours': hours(close['time'] - opened), 'kind': wait_kind('review', here['wait']),
                                 'closed_to': close['status'], 'owner_message_hour_before': asked,
                                 'owner_message_hour_before_middle': control,
                                 'opened': iso(opened), 'closed': iso(close['time']),
                                 'closed_by': close['session'], 'dispatchers': holders})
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
        elif earlier_milestone(number, inits, batch['launched']):
            shape = 'sequential'
        else:
            shape = 'alone'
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
            saver = save['session']
            best = note = look = None
            busy = False
            seen_dispatcher = False
            holders = dispatcher_at(number, inits, worker_ids, moment)
            for did in holders:
                d = by_id.get(did)
                if not d or not d['all'] or d['all'][-1] < moment:
                    continue
                seen_dispatcher = True
                at = bisect.bisect_left(d['all'], moment)
                busy |= bool(at and d['all'][at - 1] > moment - BUSY)
                tasks = {t for t, (efforts_, ids) in d['bg_tasks'].items() if number in efforts_ or saver in ids}
                # A notice counts only when it names the worker that saved.
                for when, named, locals_, notice_tasks in d['notices']:
                    if when >= moment and (saver in named or any(LOCAL.get(x) == saver for x in locals_)
                                           or tasks & set(notice_tasks)):
                        best = when if best is None else min(best, when)
                        break
                for when, refs, initiatives in d['refs']:
                    if when >= moment and (number in refs or initiatives & (inits | {'*'})):
                        note = when if note is None else min(note, when)
                        break
                # A tool call naming the worker that saved, or a task started for it.
                for when, ids, task_refs in d['looks']:
                    if when >= moment and (saver in ids or task_refs & tasks):
                        look = when if look is None else min(look, when)
                        break
            first = min([t for t in (best, note, look) if t], default=None)
            reads.append({
                'effort': number, 'group': group, 'shape': shape, 'repo': saves[-1]['repo'],
                'status': save['status'],
                'wait': wait_kind(save['status'], save['wait']), 'saved': iso(moment),
                'dispatcher_seen': seen_dispatcher, 'busy': busy,
                'first_read_min': minutes(first - moment) if first else None,
                'note_read_min': minutes(note - moment) if note else None,
                'read_at': iso(first), 'read_via': None if first is None else
                ('notice' if first == best else 'tool call'), 'saved_by': saver,
                'worker': '+'.join(sorted({s['provider'] for s in mine})) or 'unknown',
                'dispatchers': holders,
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
            'long_reviews': review_spans, 'review_start_unknown': unknown_starts,
            'returns_from_review': returns, 'fix_commits_after_review': fix_commits if mine else None,
            'worker_sessions': len(mine), 'tokens': dict(sorted(tokens.items())),
            'owner_messages': owner if any(s['efforts'] == {number} for s in sessions.values()) else None,
            'live_workers_mean': round(statistics.mean(lives), 2) if lives else None,
            'live_workers_max': max(lives) if lives else None})
    batches = []
    members_of = collections.defaultdict(list)
    for row in rows:
        if row['batch'] in {b['batch'] for b in batch_of.values()}:
            members_of[row['batch']].append(row)
    for name, items in sorted(members_of.items()):
        first = min(batch_of[r['effort']]['launched'] for r in items)
        last = max(utc(r['ended']) if r['ended'] else until for r in items)
        samples = [first + i * LIVE for i in range(int((last - first) / LIVE) + 1)]
        together = [sum(bool((s := status_at(efforts[r['effort']], t)) and s['status'] == 'active')
                        for r in items) for t in samples]
        batches.append({
            'batch': name, 'dispatcher': batch_of[items[0]['effort']]['dispatcher'][:8],
            'efforts': sorted(r['effort'] for r in items), 'size': len(items),
            'repos': sorted({r['repo'] for r in items}), 'groups': sorted({r['group'] for r in items}),
            'shapes': sorted({r['shape'] for r in items}), 'launched': iso(first),
            'span_hours': hours(last - first), 'finished': sum(bool(r['ended']) for r in items),
            'members_active_mean': round(statistics.mean(together), 2) if together else None,
            'members_active_max': max(together) if together else None,
            'live_workers_mean': round(statistics.mean(live_at(t) for t in samples), 2) if samples else None})
    return rows, reads, launches, batches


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
        groups[(row['group'], row['shape'], row['provider'], row['repo'])].append(row)
    out = []
    for (group, shape, provider, repo), items in sorted(groups.items()):
        finished = [r['hours_to_end'] for r in items if 'hours_to_end' in r]
        total = lambda r: sum(r['tokens'].get(k, 0) for k in ('fresh', 'write', 'read', 'out'))  # noqa: E731
        item_reads = [x for x in reads if x['effort'] in {r['effort'] for r in items}]
        observed = [x['first_read_min'] for x in item_reads if x['first_read_min'] is not None]
        out.append({
            'group': group, 'shape': shape, 'provider': provider, 'repo': repo, 'efforts': len(items),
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
    parser.add_argument('--dispatcher-rule', choices=('record', 'any'), default='record',
                        help="record: the dispatcher of record at each save (default); "
                             "any: the earliest match across every candidate, the rule before review")
    args = parser.parse_args()
    RULE['dispatcher'] = args.dispatcher_rule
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
    resolve_sends(sessions)
    for session in sessions.values():
        session['times'].sort()
        session['all'] = sorted(session['times'] + session['heard'])
        drop_sent(session)
    if args.live_at:
        activity = worker_activity(sessions)
        report = {}
        for stamp in args.live_at.split(','):
            moment = utc(stamp)
            report[iso(moment)] = sorted((
                {'session': sid[:8], 'efforts': sorted(sessions[sid]['efforts'])}
                for sid, times in activity.items() if live_count({sid: times}, moment)), key=lambda x: x['session'])
        json.dump(report, sys.stdout, indent=1, sort_keys=True)
        sys.stdout.write('\n')
        return
    rows, reads, launches, batches = measure(timeline, bodies, sessions, since, until)
    if args.efforts:
        wanted = {int(n) for n in args.efforts.split(',')}
        report = {'efforts': [r for r in rows if r['effort'] in wanted],
                  'reads': [x for x in reads if x['effort'] in wanted]}
    else:
        report = {'coverage': coverage(rows, reads, sessions, since, until),
                  'groups': aggregate(rows, reads), 'batches': batches,
                  'waits_by_live_workers': by_live(reads),
                  'where_time_goes': where_time_goes(rows),
                  'shared_tokens': shared_tokens(sessions, launches), 'efforts': rows, 'reads': reads}
    json.dump(report, sys.stdout, indent=1, sort_keys=True)
    sys.stdout.write('\n')


if __name__ == '__main__':
    main()
