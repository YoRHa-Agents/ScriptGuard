import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]


class DocsAssetTests(unittest.TestCase):
    def read_text(self, relative_path: str) -> str:
        return (ROOT / relative_path).read_text(encoding="utf-8")

    def test_readme_has_operations_navigation(self) -> None:
        readme = self.read_text("README.md")
        self.assertIn("[QUICK NAVIGATION]", readme)
        self.assertIn("docs/user-guide/en/index.md", readme)
        self.assertIn("https://yorha-agents.github.io/ScriptGuard/", readme)

    def test_user_guides_exist_with_core_sections(self) -> None:
        guide_en = self.read_text("docs/user-guide/en/index.md")
        guide_zh = self.read_text("docs/user-guide/zh/index.md")

        self.assertIn("[SECTION 05] CLI Reference", guide_en)
        self.assertIn("[SECTION 10] Service Management", guide_en)
        self.assertIn("[SECTION 05] CLI 参考", guide_zh)
        self.assertIn("[SECTION 10] Service 管理", guide_zh)

    def test_pages_landing_links_demo_and_reference_docs(self) -> None:
        landing = self.read_text("docs/index.html")
        self.assertIn("YoRHa Wrapper Preservation System", landing)
        self.assertIn('href="./demo/"', landing)
        self.assertIn("KEEP THE WRAPPER. REPLACE THE BINARY.", landing)
        self.assertIn("docs/user-guide/en/index.md", self.read_text("README.md"))

    def test_demo_styles_include_new_visual_system(self) -> None:
        styles = self.read_text("demo/styles.css")
        self.assertIn(".system-indicator", styles)
        self.assertIn("@keyframes brandType", styles)
        self.assertIn("repeating-linear-gradient", styles)
        self.assertIn("@media (max-width: 900px)", styles)

    def test_mock_api_has_geometric_icons_and_system_status(self) -> None:
        mock_api = self.read_text("demo/mock-api.js")
        self.assertIn('FileChanged: "[CH]"', mock_api)
        self.assertIn('RestoreCompleted: "[OK]"', mock_api)
        self.assertIn("function systemStatus", mock_api)
        self.assertIn("function setSystemIndicator", mock_api)

    def test_demo_pages_share_meta_nav_and_indicator(self) -> None:
        pages = [
            "demo/index.html",
            "demo/files.html",
            "demo/rules.html",
            "demo/history.html",
            "demo/deploy.html",
            "demo/settings.html",
        ]

        for page in pages:
            content = self.read_text(page)
            with self.subTest(page=page):
                self.assertIn('property="og:title"', content)
                self.assertIn('id="system-indicator"', content)
                self.assertIn('[DX]</span> Dashboard', content)
                self.assertIn('[FL]</span> Files', content)
                self.assertIn('[ST]</span> Settings', content)

    def test_pages_workflow_stages_docs_and_demo(self) -> None:
        workflow = self.read_text(".github/workflows/pages.yml")
        self.assertIn("cp -r docs/. _site/", workflow)
        self.assertIn("cp -r demo/. _site/demo/", workflow)
        self.assertIn("actions/deploy-pages@v4", workflow)


if __name__ == "__main__":
    unittest.main()
