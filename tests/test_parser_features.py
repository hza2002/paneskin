import unittest

from check_parser_features import check


def graph(features, version="0.7.0"):
    return {
        "packages": [{"id": "parser", "name": "vtparse", "version": version}],
        "resolve": {"nodes": [{"id": "parser", "features": features}]},
    }


class ParserFeatures(unittest.TestCase):
    def test_accepts_bounded_profile(self):
        self.assertEqual(check(graph(["no_std"])), [])

    def test_rejects_unified_unbounded_profiles(self):
        for features in [
            ["std"],
            ["no_std", "std"],
            ["no_std", "alloc"],
            ["no_std", "future"],
            [],
        ]:
            with self.subTest(features=features):
                self.assertTrue(check(graph(features)))

    def test_requires_reviewed_version_and_resolved_package(self):
        self.assertTrue(check(graph(["no_std"], version="0.8.0")))
        self.assertTrue(check({"packages": [], "resolve": {"nodes": []}}))
        duplicate = graph(["no_std"])
        duplicate["packages"].append(
            {"id": "another", "name": "vtparse", "version": "0.7.0"}
        )
        self.assertTrue(check(duplicate))
        missing = graph(["no_std"])
        missing["resolve"]["nodes"] = []
        self.assertTrue(check(missing))


if __name__ == "__main__":
    unittest.main()
