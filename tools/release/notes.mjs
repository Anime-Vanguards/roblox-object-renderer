// Writes the release notes: the renamed names first in the first release after the rename (docs/renamed.md), the
// public commit subjects since the previous release, how to install and verify the binaries, and where the source is.
// Needs the full git history and the release tags.
import { ROOT, commitSubjects, git, identity, main, renamedSection, sourceText, write } from "./common.mjs";
import { version } from "./version.mjs";

const RELEASE_TAG = /^v\d+\.\d+\.\d+$/;
const FENCE = "```";

/** The newest release tag before `commit`, or undefined for the first release. */
function previousReleaseTag(tag, commit, root) {
	// only release tags that are ancestors of this commit bound the changelog
	const tags = git(["tag", "--merged", "HEAD", "--sort=-version:refname"], root)
		.split("\n")
		.filter((name) => RELEASE_TAG.test(name) && name !== tag);
	return tags.find((name) => git(["rev-parse", `${name}^{commit}`], root) !== commit);
}

/** One bullet per commit subject (its correction, if notes-corrections.json has one), oldest first. */
function changelog(previous, root) {
	const subjects = commitSubjects(previous ? `${previous}..HEAD` : "HEAD", root);
	// A subject is only ever text in a file, never a shell command or a workflow expression.
	const escape = (subject) => subject.replace(/[<>]/g, (char) => (char === "<" ? "&lt;" : "&gt;"));
	return subjects.map((subject) => `- ${escape(subject)}`).join("\n");
}

export function notes(options, root = ROOT) {
	const manifestVersion = version(root, options.tag);
	const tag = options.tag ?? `v${manifestVersion}`;
	const commit = git(["rev-parse", "HEAD"], root);
	const info = identity(manifestVersion, tag, commit, options.repository);

	const previous = previousReleaseTag(tag, commit, root);
	const bullets = changelog(previous, root);
	const renamed = renamedSection(previous, root);
	const sections = [
		`# r-object ${tag}`,
		renamed,
		// (after the Renamed section the subjects need a heading of their own, or they read as its last part)
		renamed && "## Changes",
		bullets || "No commit subjects.",
		"## Installing",
		"Download the zip for your platform from this release and extract r-object, or add to rokit.toml:",
		`${FENCE}toml\nr-object = "${info.repository}@${manifestVersion}"\n${FENCE}`,
		"Use rokit 1.0 or later on Linux and macOS; 0.2.x cannot identify this executable by the repository name. Built-in Roblox content is read from your own Roblox install or R_OBJECT_ROBLOX_CONTENT. See docs/building.md at the tag for standalone commands and cache paths.",
		"## Verifying",
		"Check the zip against SHA256SUMS, then run:",
		`${FENCE}sh\ngh attestation verify <zip> -R ${info.repository}\n${FENCE}`,
		sourceText(info),
	];
	const text = sections.filter(Boolean).join("\n\n");
	write(options.output, text);
	return text;
}

main(import.meta.url, (options) => notes(options));
