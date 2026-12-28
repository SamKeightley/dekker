from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import dekker_lift as dl


SAMPLE_C = """
#define MAX_ENTS 512

typedef enum status_code {
    STATUS_OK = 0,
    STATUS_ERR = 1,
} status_code;

typedef struct particle_aos {
    float pos_x;
    float vel_x;
    uint32_t entity_id;
    uint64_t flags;
    struct particle_aos *next;
} particle_aos;

void init_pool(void) {
    void *p = malloc(1024);
    if (p != NULL) { free(p); }
}
"""


class LiftTests(unittest.TestCase):
    def test_lifts_aos_struct_and_enum_with_review_notes(self):
        res = dl.lift_c_source(SAMPLE_C, namespace="Migrated.Sim", default_cap=512)
        self.assertEqual(res["enums_lifted"], 1)
        self.assertEqual(res["regions_lifted"], 1)
        dk = res["dekker_source"]
        self.assertIn("namespace Migrated.Sim;", dk)
        self.assertIn("enum StatusCode : u32 {", dk)
        self.assertIn("StatusOk = 0,", dk)
        self.assertIn("region ParticleAos[512] {", dk)
        self.assertIn("f32 PosX;", dk)
        self.assertIn("u32 EntityId;", dk)
        self.assertIn("u64 Flags;", dk)
        joined = "\n".join(res["warnings"])
        self.assertIn("DK-LIFT-HEAP", joined)
        self.assertIn("DK-LIFT-FREE", joined)
        self.assertIn("DK-LIFT-NULL", joined)
        self.assertIn("DK-LIFT-MACRO", joined)
        self.assertIn("DK-LIFT-TYPE", joined)

    def test_cli_output(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp = Path(tmp)
            c_in = tmp / "in.c"
            dk_out = tmp / "out.dk"
            c_in.write_text(SAMPLE_C, encoding="utf-8")
            self.assertEqual(dl.main([str(c_in), "--namespace", "Demo.Lift", "-o", str(dk_out), "--json"]), 0)
            self.assertTrue(dk_out.is_file())
            self.assertIn("region ParticleAos[1024]", dk_out.read_text(encoding="utf-8"))


if __name__ == "__main__":
    unittest.main()
