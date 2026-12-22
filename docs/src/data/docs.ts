const name = "hear";
const description = "Capture, inspect and verify system audio from the terminal";
const repoUrl = "https://github.com/amxv/hear";

export const siteConfig = {
  name,
  strapline: description,
  description,
  repoUrl,
  accentColor: "#b7410e",
  accentColorDark: "#f28c52",
  footerSections: [
    {
      title: name,
      text: description
    },
    {
      title: "Install",
      text: "One program for macOS, Linux and Windows, from npm or GitHub Releases."
    },
    {
      title: "Repository",
      linkPrefix: "Source: ",
      linkHref: repoUrl,
      linkLabel: repoUrl.replace("https://", "")
    }
  ]
} as const;

export const docCategories = ["Start", "Reference", "For maintainers"] as const;

export const primaryNav = [
  { href: "/docs", label: "Docs" },
  { href: siteConfig.repoUrl, label: "GitHub", external: true }
];
