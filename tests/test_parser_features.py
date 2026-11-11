import unittest

from check_parser_features import REVIEWED, check


def graph():
    return {
        "packages": [
            {"id": name, "name": name, "version": version}
            for name, (version, _) in REVIEWED.items()
        ],
        "resolve": {
            "nodes": [
                {"id": name, "features": sorted(features)}
                for name, (_, features) in REVIEWED.items()
            ]
        },
    }


class ParserFeatures(unittest.TestCase):
    def test_accepts_bounded_profile(self):
        self.assertEqual(check(graph()), [])

    def test_rejects_unified_unbounded_profiles(self):
        for name in REVIEWED:
            for feature in ("std", "alloc", "future"):
                with self.subTest(name=name, feature=feature):
                    data = graph()
                    node = next(n for n in data["resolve"]["nodes"] if n["id"] == name)
                    node["features"].append(feature)
                    self.assertTrue(check(data))
        data = graph()
        data["resolve"]["nodes"][0]["features"] = []
        self.assertTrue(check(data))

    def test_requires_each_reviewed_version_and_resolved_package(self):
        for name in REVIEWED:
            for failure in ("version", "missing", "duplicate", "unresolved"):
                with self.subTest(name=name, failure=failure):
                    data = graph()
                    package = next(p for p in data["packages"] if p["name"] == name)
                    if failure == "version":
                        package["version"] = "99.0.0"
                    elif failure == "missing":
                        data["packages"].remove(package)
                    elif failure == "duplicate":
                        data["packages"].append(dict(package, id="another"))
                    else:
                        data["resolve"]["nodes"] = [
                            n for n in data["resolve"]["nodes"] if n["id"] != name
                        ]
                    self.assertTrue(check(data))


if __name__ == "__main__":
    unittest.main()
