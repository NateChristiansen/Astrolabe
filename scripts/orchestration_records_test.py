import datetime as dt
import unittest

import orchestration_records as o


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

    def test_blocked_on_a_machine(self):
        self.assertEqual(o.wait_kind('blocked', 'the Mac and both Decks free in the machine queue'), 'machine')
        self.assertEqual(o.wait_kind('blocked', 'dispatcher: worktree'), 'machine')
        self.assertEqual(o.wait_kind('blocked', 'dispatcher: answer the question'), 'dispatcher')


class Live(unittest.TestCase):
    def test_counts_efforts_with_a_worker_record_in_the_last_ten_minutes(self):
        activity = {1: [at(0), at(5)], 2: [at(0)], 3: [at(20)]}
        self.assertEqual(o.live_count(activity, at(12)), 1)
        self.assertEqual(o.live_count(activity, at(9)), 2)
        self.assertEqual(o.live_count(activity, at(25)), 1)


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


class SentMessages(unittest.TestCase):
    def test_a_message_another_session_sent_is_not_the_owners(self):
        o.SENT[:] = [o.squash("codex queue --message 'Your brief is at /notes/brief.md. Read it and do the review.'")]
        session = {'owner': [at(1), at(2)], 'owner_text': [
            (at(1), o.squash('Your brief is at /notes/brief.md. Read it and do the review.')),
            (at(2), o.squash('why did the export fail on the deck last night?'))]}
        o.drop_sent(session)
        self.assertEqual(session['owner'], [at(2)])
        o.SENT.clear()


class Spearman(unittest.TestCase):
    def test_perfect_and_too_few(self):
        self.assertEqual(o.spearman([(1, 1), (2, 2), (3, 3)]), 1.0)
        self.assertIsNone(o.spearman([(1, 1), (2, 2)]))


if __name__ == '__main__':
    unittest.main()
