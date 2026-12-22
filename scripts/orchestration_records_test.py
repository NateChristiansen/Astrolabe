import datetime as dt
import json
import os
import subprocess
import sys
import tempfile
import unittest

import orchestration_records as o

HERE = os.path.dirname(os.path.abspath(__file__))


def at(minute):
    return dt.datetime(2026, 12, 9, 8, 0, tzinfo=dt.timezone.utc) + dt.timedelta(minutes=minute)


class FrontMatter(unittest.TestCase):
    def test_reads_quoted_and_bare_values(self):
        text = '---\nstatus: review\nwaits_for: "dispatcher: review and land"\n---\n# 0001 A note\n'
        self.assertEqual(o.front_matter(text), {'status': 'review', 'waits_for': 'dispatcher: review and land'})

    def test_no_front_matter(self):
        self.assertEqual(o.front_matter('# title'), {})


class WaitKind(unittest.TestCase):
    def test_a_dispatcher_review_that_mentions_the_owner_stays_the_dispatchers(self):
        wait = "dispatcher: review, then the owner's look on the Deck"
        self.assertEqual(o.wait_kind('review', wait), 'dispatcher review')

    def test_an_owner_look_through_the_dispatcher_is_the_owners(self):
        self.assertEqual(o.wait_kind('review', 'dispatcher: owner play the combined build'), 'owner')

    def test_landing_and_owner_waits(self):
        self.assertEqual(o.wait_kind('review', 'dispatcher: land'), 'to land')
        self.assertEqual(o.wait_kind('review', 'owner: land'), 'owner')

    def test_a_review_wait_without_a_known_prefix_is_not_the_dispatchers(self):
        # Defect: any wait containing "review" counted as dispatcher review, whoever it named.
        self.assertEqual(o.wait_kind('review', 'Fable: review'), 'other')

    def test_blocked_on_a_machine(self):
        self.assertEqual(o.wait_kind('blocked', 'the Mac and both Decks free in the machine queue'), 'machine')
        self.assertEqual(o.wait_kind('blocked', 'dispatcher: worktree'), 'machine')
        self.assertEqual(o.wait_kind('blocked', 'dispatcher: answer the question'), 'dispatcher')


class Live(unittest.TestCase):
    def test_counts_worker_sessions_with_a_record_in_the_last_ten_minutes(self):
        activity = {'a': [at(0), at(5)], 'b': [at(0)], 'c': [at(20)]}
        self.assertEqual(o.live_count(activity, at(12)), 1)
        self.assertEqual(o.live_count(activity, at(9)), 2)
        self.assertEqual(o.live_count(activity, at(25)), 1)

    def test_two_workers_on_one_effort_count_twice(self):
        # Defect: activity was keyed by effort, so two live workers on one effort counted once
        # and a worker bound to two efforts not at all.
        sessions = {sid: dict(o.new_session(sid, 'claude'), worker=True, efforts={7}, times=[at(1)])
                    for sid in ('one', 'two')}
        sessions['many'] = dict(o.new_session('many', 'claude'), worker=True, efforts={7, 8}, times=[at(2)])
        self.assertEqual(o.live_count(o.worker_activity(sessions), at(5)), 3)


class ReviewStart(unittest.TestCase):
    def test_a_history_that_starts_in_review_has_no_known_start(self):
        # Defect: a history beginning in review raised StopIteration.
        saves = [{'time': at(0), 'status': 'review'}, {'time': at(90), 'status': 'done'}]
        self.assertIsNone(o.review_opened(saves, saves[0]))

    def test_the_start_is_the_first_review_save_after_leaving_review(self):
        saves = [{'time': at(0), 'status': 'active'}, {'time': at(10), 'status': 'review'},
                 {'time': at(20), 'status': 'review'}]
        self.assertEqual(o.review_opened(saves, saves[2]), at(10))


class Launches(unittest.TestCase):
    def test_finds_the_effort_in_either_order(self):
        self.assertEqual(o.launched('astrolabe activate --effort 545 --worker --model opus'), {545})
        self.assertEqual(o.launched('run with --worker and --effort 12'), {12})
        self.assertEqual(o.launched('astrolabe activate --effort 545'), set())


class Refs(unittest.TestCase):
    def test_note_handoff_and_command_references(self):
        efforts, initiatives = o.refs_in(
            'cat efforts/2026/12-December/0545-menus.md .handoffs/x/584-brief.md; astrolabe effort read 590')
        self.assertEqual(efforts, {545, 584, 590})
        self.assertEqual(initiatives, set())
        self.assertEqual(o.refs_in('astrolabe home')[1], {'*'})


class Spearman(unittest.TestCase):
    def test_perfect_and_too_few(self):
        self.assertEqual(o.spearman([(1, 1), (2, 2), (3, 3)]), 1.0)
        self.assertIsNone(o.spearman([(1, 1), (2, 2)]))


# ---------------------------------------------------------------- the whole run, from files

D1, D2 = '11111111-0000-4000-8000-000000000001', '22222222-0000-4000-8000-000000000002'
W1, W2, W3 = ('bbbbbbbb-0000-4000-8000-000000000001', 'cccccccc-0000-4000-8000-000000000002',
              'dddddddd-0000-4000-8000-000000000003')
FORK = 'aaaaaaaa-0000-4000-8000-00000000000f'  # sorts ahead of the worker it copies
W4 = 'eeeeeeee-0000-4000-8000-000000000004'
D3 = '33333333-0000-4000-8000-000000000003'  # a Codex dispatcher
CODEX_FORK = 'ffffffff-0000-4000-8000-00000000000f'
SOLO = '44444444-0000-4000-8000-000000000004'  # a standalone effort's own session
# Fixture files get a fixed time inside the window, whatever the runner's clock says.
STAMP = dt.datetime(2026, 12, 2, 12, 0, tzinfo=dt.timezone.utc).timestamp()
L1, L2 = 'local_' + W1[:-1] + '9', 'local_' + W2[:-1] + '9'


def t(clock, day=2):
    return f'2026-12-0{day}T{clock}:00.000Z'


class Transcript:
    def __init__(self, sid):
        self.sid, self.lines, self.n = sid, [], 0

    def record(self, kind, clock, content, usage=False):
        self.n += 1
        entry = {'type': kind, 'sessionId': self.sid, 'timestamp': clock, 'uuid': f'{self.sid[:8]}-{self.n}',
                 'message': {'role': kind, 'content': content}}
        if usage:
            entry['message'].update(id=f'msg-{entry["uuid"]}', model='claude-test',
                                    usage={'input_tokens': 1, 'output_tokens': 1})
        self.lines.append(entry)

    def tool(self, clock, name, data, result=None):
        tid = f'tu-{self.sid[:8]}-{self.n}'
        self.record('assistant', clock, [{'type': 'tool_use', 'id': tid, 'name': name, 'input': data}], usage=True)
        if result is not None:
            self.record('user', clock, [{'type': 'tool_result', 'tool_use_id': tid, 'content': result}])

    def bind(self, clock, effort=None, initiative=None, worker=True):
        flag = (f'--effort {effort}' + (' --worker' if worker else '')) if effort else f'--initiative {initiative}'
        what = f'effort {effort}' if effort else f'initiative {initiative}'
        self.tool(clock, 'Bash', {'command': f'astrolabe activate {flag}'},
                  f'Astrolabe is on in this session for {what}.')

    def write(self, folder):
        os.makedirs(folder, exist_ok=True)
        path = os.path.join(folder, self.sid + '.jsonl')
        with open(path, 'w', encoding='utf-8') as out:
            for entry in self.lines:
                out.write(json.dumps(entry, separators=(',', ':')) + '\n')
        os.utime(path, (STAMP, STAMP))


def finished(local, sid):
    return (f'<system-reminder>The session "x" you started ({local}) finished a turn. '
            f'Its Claude Code session is {sid}. It reported: done.</system-reminder>')


def build(root):
    """A frozen folder: two launchers on one initiative with a handover, concurrent workers,
    a resumed copy of one worker, a Codex thread spanning both ends of the window and a
    fork of it, a Codex dispatcher, a standalone review, two saves in one second, and a
    save after the cutoff."""
    notes = os.path.join(root, 'notes.git')
    os.makedirs(notes)
    git = ['git', '-c', 'user.name=t', '-c', 'user.email=t@example.invalid', '-C', notes]
    subprocess.run(git + ['init', '-q'], check=True)
    saves = [  # (time, effort, status, wait, initiative, session, subject)
        (t('09:00'), 103, 'review', 'dispatcher: review', 'init-a', '', 'review'),
        (t('10:00'), 101, 'active', '', 'init-a', W1, 'worker bound'),
        (t('10:00'), 102, 'active', '', 'init-a', W2, 'worker bound'),
        (t('10:00'), 104, 'active', '', '', W4, 'worker bound'),
        (t('10:30'), 103, 'done', '', 'init-a', '', 'done'),
        (t('10:30'), 104, 'review', 'dispatcher: review', '', W4, 'review'),
        (t('10:40'), 102, 'review', 'dispatcher: review', 'init-a', W2, 'review'),
        (t('11:00'), 101, 'review', 'dispatcher: review', 'init-a', W1, 'review'),
        (t('12:05'), 105, 'active', '', 'init-a', '', 'worker bound'),
        (t('13:00'), 102, 'done', '', 'init-a', D1, 'done'),
        (t('14:05'), 106, 'active', '', 'init-b', '', 'worker bound'),
        (t('10:00'), 110, 'active', '', '', SOLO, 'active'),
        (t('10:30'), 110, 'review', 'owner: look', '', SOLO, 'review'),
        (t('13:30'), 110, 'done', '', '', SOLO, 'done'),
        (t('15:00'), 111, 'active', '', '', '', 'active'),
        (t('15:00'), 111, 'review', 'owner: look', '', '', 'review'),  # the same second
        (t('19:00'), 111, 'done', '', '', '', 'done'),
        (t('15:10'), 107, 'active', '', 'init-c', '', 'worker bound'),
        (t('15:10'), 108, 'active', '', 'init-c', '', 'worker bound'),
        (t('15:10'), 112, 'active', '', 'init-c', '', 'worker bound'),
        (t('09:00', day=4), 101, 'done', '', 'init-a', D1, 'done'),  # after the cutoff
    ]
    for clock, effort, status, wait, initiative, session, subject in saves:
        path = os.path.join(notes, f'efforts/2026/12-December/0{effort}-e.md')
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, 'w', encoding='utf-8') as note:
            note.write(f'---\nstatus: {status}\nwaits_for: "{wait}"\ninitiative: {initiative}\n'
                       f'session: {session}\nsaved_by: mac · claude\nrepo: repo-{effort % 2}\n---\n# e\n')
        env = dict(os.environ, GIT_AUTHOR_DATE=clock, GIT_COMMITTER_DATE=clock)
        subprocess.run(git + ['add', '-A'], check=True, env=env)
        subprocess.run(git + ['commit', '-q', '-m', f'0{effort}: {subject}'], check=True, env=env)

    projects = os.path.join(root, 'claude-projects', 'proj')
    d1, d2 = Transcript(D1), Transcript(D2)
    d1.bind(t('09:50'), initiative='init-a')
    for clock, effort in (('09:55', 101), ('09:56', 102), ('12:00', 105), ('14:00', 106)):
        d1.tool(t(clock), 'mcp__ccd_session__start_session',
                {'prompt': f'Run astrolabe activate --effort {effort} --worker, then read the brief.'}, 'started')
    d1.tool(t('10:19'), 'SendMessage', {'to': L2, 'message': 'Please also cover the empty list case in the tests.'})
    d1.record('user', t('10:42'), finished(L2, W2))
    d2.bind(t('09:58'), initiative='init-a')
    d2.tool(t('10:41'), 'Bash', {'command': 'astrolabe home'}, 'board')
    d2.tool(t('10:55'), 'SendMessage', {'to': L1, 'message': 'I am taking over this initiative from here.'})
    # A transcript read back that quotes a notice is not a notice.
    d2.tool(t('11:00'), 'Bash', {'command': 'tail old.jsonl'}, finished(L1, W1))
    d2.tool(t('11:01'), 'Bash', {'command': 'cat efforts/2026/12-December/0101-e.md'}, 'note')
    d2.record('user', t('11:03'), finished(L1, W1))
    d1.record('user', t('12:30'), 'Land 102 now, the change looks right to me and the tests pass.')
    # A dispatcher quoting its own owner in a command it sends keeps that message the owner's.
    d1.tool(t('12:31'), 'Bash', {'command': 'codex exec "Land 102 now, the change looks right to me and the tests pass."'})

    w1, w2, w3 = Transcript(W1), Transcript(W2), Transcript(W3)
    w1.record('user', t('09:59'), 'Run astrolabe activate --effort 101 --worker, then read the brief.')
    w1.bind(t('10:00'), effort=101)
    w3.bind(t('10:00'), effort=101)
    for minute in range(5, 61, 5):
        clock = t(f'{10 + minute // 60}:{minute % 60:02d}')
        w1.record('assistant', clock, [{'type': 'text', 'text': 'working'}], usage=True)
        w3.record('assistant', clock, [{'type': 'text', 'text': 'working'}], usage=True)
    w2.record('user', t('09:57'), 'Run astrolabe activate --effort 102 --worker, then read the brief.')
    w2.bind(t('10:00'), effort=102)
    w2.record('user', t('10:20'), 'Please also cover the empty list case in the tests.')
    w2.record('user', t('10:30'), 'Why does the export skip hidden rows?')
    w2.record('assistant', t('10:35'), [{'type': 'text', 'text': 'working'}], usage=True)
    # The resumed copy repeats W1's records under W1's id, then adds its own.
    fork = Transcript(FORK)
    fork.lines = [dict(entry) for entry in w1.lines]
    fork.record('assistant', t('11:30'), [{'type': 'text', 'text': 'resumed'}], usage=True)
    solo = Transcript(SOLO)
    solo.bind(t('09:59'), effort=110, worker=False)
    solo.record('user', t('13:15'), 'That looks right to me, mark it done when you are ready.')
    for transcript in (d1, d2, w1, w2, w3, fork, solo):
        transcript.write(projects)

    codex = os.path.join(root, 'codex-sessions', '2026', '12', '02')
    os.makedirs(codex)

    def tokens(clock, n):
        return {'timestamp': clock, 'type': 'event_msg', 'payload': {'type': 'token_count', 'info': {
            'total_token_usage': {'input_tokens': n, 'cached_input_tokens': 0, 'output_tokens': 0}}}}
    lines = [
        {'timestamp': '2026-11-30T23:00:00.000Z', 'type': 'session_meta', 'payload': {'id': W4, 'source': 'exec'}},
        tokens('2026-11-30T23:30:00.000Z', 5),
        {'timestamp': t('10:00'), 'type': 'response_item', 'payload': {
            'type': 'function_call', 'call_id': 'c1', 'arguments': json.dumps(
                {'command': 'astrolabe activate --effort 104 --worker'})}},
        {'timestamp': t('10:00'), 'type': 'response_item', 'payload': {
            'type': 'function_call_output', 'call_id': 'c1',
            'output': 'Astrolabe is on in this session for effort 104.'}},
        tokens(t('10:20'), 20),
        tokens('2026-12-03T05:00:00.000Z', 80),
    ]
    with open(os.path.join(codex, f'rollout-2026-12-02T10-00-00-{W4}.jsonl'), 'w', encoding='utf-8') as out:
        for line in lines:
            out.write(json.dumps(line) + '\n')
    # A fork of W4 copies its records, running totals included, and adds nothing.
    fork_lines = [{'timestamp': t('11:00'), 'type': 'session_meta', 'payload': {'id': CODEX_FORK, 'source': 'exec'}}]
    with open(os.path.join(codex, f'rollout-2026-12-02T11-00-00-{CODEX_FORK}.jsonl'), 'w', encoding='utf-8') as out:
        for line in fork_lines + lines[1:]:
            out.write(json.dumps(line) + '\n')

    def call(clock, name, data, output=None):
        found = [{'timestamp': t(clock), 'type': 'response_item', 'payload': {
            'type': 'function_call', 'name': name, 'call_id': f'c-{clock}', 'arguments': json.dumps(data)}}]
        if output:
            found.append({'timestamp': t(clock), 'type': 'response_item', 'payload': {
                'type': 'function_call_output', 'call_id': f'c-{clock}', 'output': output}})
        return found
    # The Codex dispatcher binds itself, then launches 107 through a session start and 108 through a shell.
    dispatcher = [{'timestamp': t('14:50'), 'type': 'session_meta', 'payload': {'id': D3, 'source': 'exec'}}]
    # Codex runs its commands from a script: the bind is the script's own exec_command.
    dispatcher += [{'timestamp': t('14:51'), 'type': 'response_item', 'payload': {
        'type': 'custom_tool_call', 'name': 'exec', 'call_id': 'c-bind',
        'input': 'const r=await tools.exec_command({cmd:"astrolabe activate --initiative init-c"}); text(r)'}},
        {'timestamp': t('14:51'), 'type': 'response_item', 'payload': {
            'type': 'custom_tool_call_output', 'call_id': 'c-bind',
            'output': 'Astrolabe is on in this session for initiative init-c.'}}]
    # A scripted session start whose prompt carries the worker's activate line is a launch.
    dispatcher += [{'timestamp': t('15:01'), 'type': 'response_item', 'payload': {
        'type': 'custom_tool_call', 'name': 'exec', 'call_id': 'c-start',
        'input': 'await tools.create_thread({prompt:"Run astrolabe activate --effort 112 --worker"})'}}]
    dispatcher += call('15:00', 'start_session',
                       {'prompt': 'Run astrolabe activate --effort 107 --worker, then read the brief.'}, 'started')
    dispatcher += call('15:05', 'exec_command',
                       {'cmd': 'codex exec "Run astrolabe activate --effort 108 --worker, then read the brief."'})
    with open(os.path.join(codex, f'rollout-2026-12-02T14-50-00-{D3}.jsonl'), 'w', encoding='utf-8') as out:
        for line in dispatcher:
            out.write(json.dumps(line) + '\n')


class WholeRun(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.folder = tempfile.TemporaryDirectory()
        build(cls.folder.name)
        cls.out = {rule: cls.run_rule(rule) for rule in ('record', 'any')}

    @classmethod
    def tearDownClass(cls):
        cls.folder.cleanup()

    @classmethod
    def run_rule(cls, rule):
        done = subprocess.run(
            [sys.executable, '-B', os.path.join(HERE, 'orchestration_records.py'), cls.folder.name,
             '--notes-commit', 'HEAD', '--since', '2026-12-01T00:00:00Z', '--until', '2026-12-03T00:00:00Z',
             '--group', 'a=init-a', '--dispatcher-rule', rule],
            check=True, capture_output=True, text=True)
        return json.loads(done.stdout)

    def effort(self, number, rule='record'):
        return next(r for r in self.out[rule]['efforts'] if r['effort'] == number)

    def read(self, number, rule='record'):
        return next(x for x in self.out[rule]['reads'] if x['effort'] == number)

    def test_a_handed_over_effort_is_read_by_its_dispatcher_of_record(self):
        # Defect: the earliest match across every launcher and initiative session took the read.
        self.assertEqual(self.read(101)['dispatchers'], [D2])
        self.assertEqual((self.read(101)['first_read_min'], self.read(101)['read_via']), (1.0, 'tool call'))
        self.assertEqual(self.read(102)['dispatchers'], [D1])
        self.assertEqual((self.read(102)['first_read_min'], self.read(102)['read_via']), (2.0, 'notice'))
        self.assertEqual(self.read(102, 'any')['first_read_min'], 1.0)

    def test_a_quoted_notice_in_a_tool_result_is_not_a_read(self):
        # Defect: any tool result holding a worker's id counted as a notice.
        self.assertNotEqual(self.read(101)['read_at'], '2026-12-02T11:00:00Z')

    def test_live_workers_count_sessions_not_efforts(self):
        # Defect: W1 and W3 share effort 101 and counted as one live worker.
        self.assertEqual(self.read(101)['live_workers'], 2)

    def test_a_resumed_copy_takes_neither_records_nor_tokens(self):
        # Defect: a copy sorting ahead of its parent took the parent's records and bindings.
        row = self.effort(101)
        self.assertEqual(row['worker_sessions'], 3)  # W1, W3 and the copy, which carries on W1's binding
        self.assertEqual(row['tokens']['requests'], (1 + 12) * 2 + 1)  # W1 and W3, and the copy's one

    def test_nothing_after_the_cutoff_is_counted(self):
        # Defect: a done save after the cutoff closed 101's review and ended it.
        row = self.effort(101)
        self.assertEqual((row['status'], row['ended'], row['hours_open']), ('review', None, 14.0))
        self.assertEqual(row['long_reviews'], [])
        self.assertEqual(row['review_hours'], {'dispatcher review': 13.0})

    def test_codex_tokens_are_the_window_only(self):
        # Defect: the last running total anywhere counted, opening balance included.
        self.assertEqual(self.effort(104)['tokens']['fresh'], 15)

    def test_a_codex_fork_adds_no_tokens_of_its_own(self):
        # Defect: a fork's copy of its parent's running total counted in both threads.
        self.assertEqual(self.out['record']['shared_tokens']['unbound']['total'], 0)

    def test_a_codex_dispatcher_launches_through_a_session_start_and_a_shell(self):
        # Defect: activate text inside a launch prompt was read as the dispatcher binding itself.
        for number in (107, 108, 112):
            self.assertEqual((self.effort(number)['shape'], self.effort(number)['batch']),
                             ('independent', D3[:8] + '#1'))

    def test_a_standalone_review_is_held_by_its_own_session(self):
        # Defect: with no dispatcher, the owner test came back unknown for every standalone review.
        review = self.effort(110)['long_reviews'][0]
        self.assertEqual((review['dispatchers'], review['owner_message_hour_before'],
                          review['owner_message_hour_before_middle']), ([SOLO], True, False))

    def test_two_saves_in_one_second_open_the_review(self):
        # Defect: active and review saved in the same second raised StopIteration.
        review = self.effort(111)['long_reviews'][0]
        self.assertEqual((review['hours'], review['owner_message_hour_before']), (4.0, None))

    def test_a_history_that_starts_in_review_is_counted_as_unknown(self):
        self.assertEqual(self.effort(103)['review_start_unknown'], 1)
        self.assertEqual(self.effort(103)['long_reviews'], [])

    def test_a_message_another_session_sent_is_not_the_owners(self):
        # Defect: only commands naming codex were matched, so a SendMessage counted as the owner's.
        self.assertEqual(self.effort(102)['owner_messages'], 1)

    def test_a_session_quoting_its_own_owner_keeps_the_owners_message(self):
        # Defect: a session's own codex command erased its owner's message.
        review = self.effort(102)['long_reviews'][0]
        self.assertEqual((review['hours'], review['owner_message_hour_before'],
                          review['owner_message_hour_before_middle']), (2.33, True, False))

    def test_sequential_needs_an_earlier_member_at_review_or_done(self):
        # Defect: a lone launch after an earlier wave was called sequential without a milestone.
        self.assertEqual(self.effort(101)['shape'], 'independent')
        self.assertEqual(self.effort(105)['shape'], 'sequential')
        self.assertEqual(self.effort(106)['shape'], 'alone')

    def test_groups_carry_the_repo_and_batches_their_own_span(self):
        # Defect: groups mixed repos, and no batch reported its own span or overlap.
        keys = {(g['group'], g['shape'], g['repo']) for g in self.out['record']['groups']}
        self.assertIn(('a', 'independent', 'repo-1'), keys)
        self.assertIn(('a', 'independent', 'repo-0'), keys)
        first = next(b for b in self.out['record']['batches'] if b['efforts'] == [101, 102])
        self.assertEqual((first['repos'], first['members_active_max']), (['repo-0', 'repo-1'], 2))


if __name__ == '__main__':
    unittest.main()
