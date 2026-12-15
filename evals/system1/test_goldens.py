import contextlib
import io
import os
import unittest
from unittest.mock import patch

import run


class Goldens(unittest.TestCase):
    def test_inputs(self):
        questions, cases = run.load()
        self.assertEqual(set(questions), {"family", "skill", "changes"})
        for case in cases:
            self.assertEqual(run.payload(case, questions),
                             {"state": case["task"], "questions": questions})

    def test_strict_answers(self):
        questions, _ = run.load()
        answers = {"family": {"choice": "analysis"}, "skill": {"choice": "architecture"}}
        for invalid in (True, "false", 0.5, -1, 2, float("nan")):
            with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                run.evaluate(dict(answers, changes={"noul": invalid}), questions)
        answers["changes"] = {"noul": 0.1}
        answers["skill"]["choice"] = "unlisted"
        with self.assertRaises(ValueError):
            run.evaluate(answers, questions)

    @patch("run.request")
    def test_budget_and_regression(self, request):
        _, cases = run.load()
        request.return_value = {"family": {"choice": "analysis"},
                                "skill": {"choice": "architecture"},
                                "changes": {"noul": 0.01}}
        with contextlib.redirect_stdout(io.StringIO()), patch.dict(
                os.environ, dict.fromkeys(run.KEYS, "a" * 32)):
            with patch("sys.argv", ["run.py"]):
                self.assertEqual(run.main(), 0)
                request.assert_not_called()
            with patch("sys.argv", ["run.py", "--live"]):
                self.assertEqual(run.main(), 1)
                self.assertEqual(request.call_count, 2 * len(cases))
                self.assertLessEqual(request.call_count, 8)

    @patch("run.request", side_effect=TimeoutError("private"))
    def test_stop_on_provider_error(self, request):
        with patch.dict(os.environ, dict.fromkeys(run.KEYS, "a" * 32)), \
                patch("sys.argv", ["run.py", "--live"]), self.assertRaises(SystemExit) as error:
            run.main()
        request.assert_called_once()
        self.assertNotIn("private", str(error.exception))
