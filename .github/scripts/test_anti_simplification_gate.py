import unittest
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from anti_simplification_gate import analyze_diff


class TestAntiSimplificationGate(unittest.TestCase):
    def test_detects_removed_route_and_pub_fn(self):
        diff = """--- a/src/routes/agents.rs
+++ b/src/routes/agents.rs
@@ -10,2 +10,0 @@
-    .route("/api/agents/:name/routing", get(get_agent_routing_handler))
-pub async fn get_agent_routing_handler() {}
"""
        removals = analyze_diff(diff)
        kinds = {r.kind for r in removals}
        self.assertIn("route", kinds)
        self.assertIn("pub_fn", kinds)

    def test_ignores_refactored_identical_line(self):
        diff = """--- a/src/lib.rs
+++ b/src/lib.rs
@@ -1,1 +1,1 @@
-pub fn keep_me() {}
+pub fn keep_me() {}
"""
        self.assertEqual(analyze_diff(diff), [])


if __name__ == "__main__":
    unittest.main()
