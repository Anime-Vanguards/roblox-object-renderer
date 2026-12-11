"""r-object's scene board (tools/board/README.md): scenes built alike in a Roblox client and in r-object, compared pixel by pixel
under the client's own noise floor.

    python tools/board/board.py list [--groups a,b]
    python tools/board/board.py capture [--groups a,b] [--takes 2] [--extra-every K] [--parallel 2] [--limit N]
    python tools/board/board.py render --r-object <r-object.exe> [--groups a,b] [--run <name>]
    python tools/board/board.py score [--groups a,b] [--run <name>] [--frames] [--write]

capture fills the reference cache (BOARD_CACHE) with the client's takes, each
take of a case in a fresh session; render draws every case with r-object into BOARD_RUNS/<run>; score compares them and,
with --write, writes board.json (and with --frames the page's frames) here.
"""

import argparse
import concurrent.futures as futures
import hashlib
import importlib.util
import json
import math
import os
import queue
import re
import shutil
import subprocess
import sys
import threading
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
SCENES = HERE / "scenes"
GROUPS = HERE / "groups"
CACHE = Path(os.environ.get("BOARD_CACHE", "board-cache"))
RUNS = Path(os.environ.get("BOARD_RUNS", "board-runs"))
CLIENT = json.loads((HERE / "client.json").read_text())
# The capture machine's tools: a session queue and the client's CLI (BOARD_CACHE/machine.json: sessionQueue, simCli),
# the folder holding the client's Studio builds, and the folder in game its capture harness watches for requests
# (captureFolder).
MACHINE = json.loads((CACHE / "machine.json").read_text()) if (CACHE / "machine.json").exists() else {}
STUDIOS = Path(MACHINE.get("studios", "studios"))
CAPTURE = MACHINE.get("captureFolder", "__Capture")
SCHEMA = 1


def log(*parts):
	print(*parts, file=sys.stderr, flush=True)


# --- cases -----------------------------------------------------------------------------------------------------

def source(name):
	return (SCENES / f"{name}.luau").read_text(encoding="utf-8").replace("\r\n", "\n")


def load_groups(only=None, per_group=0):
	"""Every group module in groups/ (sorted by file name), as (id, title, cases)."""
	sys.path.insert(0, str(HERE))
	out = []
	mods = []
	restorable = restored()
	for path in sorted(GROUPS.glob("*.py")):
		if path.name.startswith("_"):
			continue
		gid = path.stem.replace("_", "-")
		if only and gid not in only:
			continue
		spec = importlib.util.spec_from_file_location(f"board_group_{path.stem}", path)
		mod = importlib.util.module_from_spec(spec)
		spec.loader.exec_module(mod)
		mods.append((getattr(mod, "ORDER", 50), gid, mod))
	for _, gid, mod in sorted(mods, key=lambda m: (m[0], m[1])):
		cases = mod.cases()
		names = [c["name"] for c in cases]
		dupes = {n for n in names if names.count(n) > 1}
		if dupes:
			raise SystemExit(f"board: group {gid} names {sorted(dupes)} twice")
		for c in cases:
			c["group"] = gid
			c["key"] = case_key(c)
			check_restored(gid, c, restorable)
		if per_group:
			cases = cases[:: max(1, len(cases) // per_group)][:per_group]
		out.append((gid, mod.TITLE, cases))
	return out


def restored():
	"""The Lighting properties board.reset puts back before every case: board.LIGHTING's keys and the three it sets
	apart. A client keeps whatever a case sets into the next case, so a case may set only these."""
	text = source("_board")
	table = re.search(r"board\.LIGHTING = \{(.*?)\n\}", text, re.S).group(1)
	names = set(re.findall(r"^\t(\w+) =", table, re.M))
	return names | {"LightingStyle", "PrioritizeLightingQuality", "Technology"}


def check_restored(gid, c, restorable):
	extra = {pair[0] for pair in c["context"].get("lighting") or []} - restorable
	if extra:
		raise SystemExit(f"board: {gid}/{c['name']} sets Lighting.{', '.join(sorted(extra))}, which board.reset does not put "
			"back, so it would leak into the next case in the client: add it to board.LIGHTING in scenes/_board.luau")


def all_cases(only=None, per_group=0):
	return [c for _, _, cases in load_groups(only, per_group) for c in cases]


def code(text):
	"""Luau source without its blank lines, whole-line comments and trailing spaces: what runs, so a reworded comment
	keeps every case's references."""
	return "\n".join(line.rstrip() for line in text.splitlines() if line.strip() and not line.lstrip().startswith("--"))


def case_key(c):
	"""What decides a case's pixels on either side: its scene's sources, Context, camera, size, quality, settle and
	frames, and how the client gets its assets (client.json `assets`: a client cut off from the network draws every
	material, MaterialVariant and asset-id texture flat, so its takes must never stand in for a networked client's)."""
	body = {"prelude": code(source("_board")), "builder": code(source(c["scene"])), "context": c["context"],
		"camera": c["camera"], "size": c["size"], "quality": c["quality"], "settle": c["settle"], "frames": c["frames"],
		"assets": CLIENT["assets"], "job": code((HERE / "client-job.luau").read_text(encoding="utf-8"))}
	if "time" in c:
		body["time"] = c["time"]
	# (a GUI case's client runs Roblox's core scripts, with the flags they need in the sim: README.md "GUI cases")
	if c.get("gui"):
		body["gui"] = {"coreScripts": CORE_SCRIPTS, "flags": CORE_FLAGS}
	return hashlib.sha256(json.dumps(body, sort_keys=True, separators=(",", ":")).encode()).hexdigest()[:24]


def luau(v):
	"""A JSON-like value as a Luau literal."""
	if v is None:
		raise ValueError("board: a case's Context may not hold null")
	if v is True:
		return "true"
	if v is False:
		return "false"
	if isinstance(v, int):
		return str(v)
	if isinstance(v, float):
		if not math.isfinite(v):
			raise ValueError("board: a case's Context may not hold inf or nan")
		return repr(v)
	if isinstance(v, str):
		out = []
		for ch in v:
			if ch in "\\\"":
				out.append("\\" + ch)
			elif ch == "\n":
				out.append("\\n")
			elif 32 <= ord(ch) < 127:
				out.append(ch)
			else:
				out.append("\\u{%x}" % ord(ch))
		return '"' + "".join(out) + '"'
	if isinstance(v, (list, tuple)):
		return "{" + ", ".join(luau(x) for x in v) + "}"
	if isinstance(v, dict):
		return "{" + ", ".join(f"[{luau(k)}] = {luau(x)}" for k, x in v.items()) + "}"
	raise TypeError(f"board: cannot write {type(v)} as Luau")


# Enum values a MaterialService place needs (lune's Enum, the client's 0.747 API)
ENUM_VALUES = {
	"Material": {"Plastic": 256, "SmoothPlastic": 272, "Neon": 288, "Wood": 512, "WoodPlanks": 528, "Marble": 784,
		"Basalt": 788, "Slate": 800, "CrackedLava": 804, "Concrete": 816, "Limestone": 820, "Granite": 832, "Pavement": 836,
		"Brick": 848, "Pebble": 864, "Cobblestone": 880, "Rock": 896, "Sandstone": 912, "CorrodedMetal": 1040,
		"DiamondPlate": 1056, "Foil": 1072, "Metal": 1088, "Grass": 1280, "LeafyGrass": 1284, "Sand": 1296, "Fabric": 1312,
		"Snow": 1328, "Mud": 1344, "Ground": 1360, "Asphalt": 1376, "Salt": 1392, "Ice": 1536, "Glacier": 1552,
		"Glass": 1568, "ForceField": 1584, "Air": 1792, "Water": 2048, "Cardboard": 2304, "Carpet": 2305,
		"CeramicTiles": 2306, "ClayRoofTiles": 2307, "RoofShingles": 2308, "Leather": 2309, "Plaster": 2310, "Rubber": 2311},
	"MaterialPattern": {"Regular": 0, "Organic": 1},
}


def xml_text(v):
	return str(v).replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;").replace('"', "&quot;")


def xml_prop(name, v):
	"""One property of a MaterialService place in Roblox's XML form."""
	if isinstance(v, bool):
		return f'<bool name="{name}">{"true" if v else "false"}</bool>'
	if isinstance(v, (int, float)):
		return f'<float name="{name}">{float(v)!r}</float>'
	if isinstance(v, str):
		if name.endswith("Map") or name in ("EmissiveMask", "TexturePack"):
			return f'<Content name="{name}"><url>{xml_text(v)}</url></Content>'
		return f'<string name="{name}">{xml_text(v)}</string>'
	if isinstance(v, dict) and "$e" in v:
		kind, item = v["$e"].split(".")
		return f'<token name="{name}">{ENUM_VALUES[kind][item]}</token>'
	if isinstance(v, dict) and "$c3" in v:
		r, g, b = v["$c3"]
		return f'<Color3 name="{name}"><R>{r}</R><G>{g}</G><B>{b}</B></Color3>'
	raise SystemExit(f"board: no place form for {name} = {v!r}")


def r_object_side(c):
	"""The Context r-object's script gets, and the MaterialService place r-object takes with --materials-from (or None).
	MaterialService's state (Use2022Materials, a MaterialVariant's BaseMaterial, the base material overrides) needs a
	capability r-object's scripts don't run with, so r-object takes it the way it takes a saved place's MaterialService. The
	client builds it from the same specs in its job (identity 8). Context.side tells the prelude which side it is on."""
	ctx = json.loads(json.dumps(c["context"]))
	ctx["side"] = "r-object"
	world = ctx.get("world") or []
	variants = [s for s in world if s.get("parent") == "MaterialService"]
	writes = [t for t in ctx.get("services") or [] if t[0] == "MaterialService"]
	if not variants and not writes:
		return ctx, None
	ctx["world"] = [s for s in world if s.get("parent") != "MaterialService"]
	ctx["services"] = [t for t in ctx.get("services") or [] if t[0] != "MaterialService"]
	props = {"Use2022Materials": True}
	props.update({name: value for _, name, value in writes})
	out = ['<roblox version="4">', '<Item class="MaterialService" referent="RBXMS"><Properties>',
		'<string name="Name">MaterialService</string>']
	for name, value in props.items():
		out.append(xml_prop("Use2022MaterialsXml" if name == "Use2022Materials" else name, value))
	out.append("</Properties>")
	for k, spec in enumerate(variants):
		if spec["class"] != "MaterialVariant" or spec.get("children"):
			raise SystemExit(f"board: {c['group']}/{c['name']}: MaterialService holds only MaterialVariants here")
		out.append(f'<Item class="MaterialVariant" referent="RBXMV{k}"><Properties>')
		out.extend(xml_prop(name, value) for name, value in spec["props"])
		out.append("</Properties></Item>")
	out.append("</Item>\n</roblox>\n")
	return ctx, "\n".join(out)


# Roblox's own GUI (README.md "GUI cases"). A script r-object runs is a recording of play, over which r-object draws that GUI (the
# top bar, the player list) when r-interface is there, as a GUI case's client does with its core scripts. Both sides turn it
# off as a game would, which leaves what a player's client leaves (notes/render.md "Roblox's own GUI").
NO_CHROME = ('\tpcall(function()\n\t\tlocal starter = game:GetService("StarterGui")\n'
	'\t\tstarter:SetCoreGuiEnabled(Enum.CoreGuiType.All, false)\n\t\tstarter:SetCore("TopbarEnabled", false)\n\tend)\n')
# (the client's side, ahead of the prelude in a GUI case's job: SetCore fails until the core scripts have registered
# TopbarEnabled, so it is tried for up to two seconds)
CLIENT_NO_CHROME = """do
	local starter = game:GetService("StarterGui")
	pcall(function()
		starter:SetCoreGuiEnabled(Enum.CoreGuiType.All, false)
	end)
	for _ = 1, 120 do
		if pcall(function()
			starter:SetCore("TopbarEnabled", false)
		end) then
			break
		end
		game:GetService("RunService").RenderStepped:Wait()
	end
end
"""


# Lighting properties r-object's scripts cannot write (the prelude's write is skipped there), given to r-object as playback sets
# instead, so its picture follows them as the client's does. Enum items by their number (LightingStyle Realistic 0,
# Soft 1; Technology Legacy 0 to Future 4). An r-object that ignores a set draws as before (Technology, checked on 8f7bbb41).
SET_ON_R_OBJECT = {"LightingStyle": {"LightingStyle.Realistic": 0, "LightingStyle.Soft": 1}, "PrioritizeLightingQuality": None,
	"Technology": {"Technology.Legacy": 0, "Technology.Voxel": 1, "Technology.Compatibility": 2,
		"Technology.ShadowMap": 3, "Technology.Future": 4}}


def lighting_sets(c):
	out = []
	for name, value in c["context"].get("lighting") or []:
		if name not in SET_ON_R_OBJECT:
			continue
		items = SET_ON_R_OBJECT[name]
		text = str(items[value["$e"]]) if items else ("true" if value else "false")
		out += ["--set", f"Lighting.{name}={text}"]
	return out


def r_object_script(c, ctx=None):
	"""The .luau input r-object renders for a case: the prelude, the case's Context (r-object's side of it) and its builder."""
	ctx = r_object_side(c)[0] if ctx is None else ctx
	return (f"local board = (function()\n{source('_board')}\nend)()\nlocal CONTEXT = {luau(ctx)}\n"
		f"local build = (function()\n{source(c['scene'])}\nend)()\nreturn function(_)\n{NO_CHROME}\treturn build(CONTEXT)\nend\n")


def client_job(c, tag):
	spec = {"eye": c["camera"]["eye"], "target": c["camera"]["target"], "fov": c["camera"]["fov"],
		"settle": c["settle"], "frames": c["frames"], "gap": SETTLE_GAP, "tag": tag, "capture": CAPTURE}
	text = (HERE / "client-job.luau").read_text(encoding="utf-8").replace("\r\n", "\n")
	# (placeholders replaced last to first, so a source that happens to hold a placeholder's name is left alone)
	prelude = (CLIENT_NO_CHROME if c.get("gui") else "") + source("_board")
	for name, value in (("__SPEC__", luau(spec)), ("__CONTEXT__", luau(c["context"])),
			("__BUILDER__", source(c["scene"])), ("__PRELUDE__", prelude)):
		text = text.replace(name, value, 1)
	return text


# --- the reference client --------------------------------------------------------------------------------------

def ref_dir(c):
	return CACHE / "refs" / CLIENT["build"] / f"q{c['quality']}" / c["key"]


def takes(c):
	d = ref_dir(c)
	return sorted(d.glob("take-*.png")) if d.exists() else []


def sides(c, run, held=None):
	"""The client's takes a case is scored against, and the frame scored: r-object's in `run`, or with `held` the client's
	own take of that number, scored against its other takes as r-object would be (the rule's test of the client)."""
	tk = takes(c)
	if held is None:
		return tk, run / c["group"] / f"{c['key']}.png"
	own = ref_dir(c) / f"take-{held}.png"
	return [t for t in tk if t != own], own


def flag_file():
	"""The pinned engine flags (client.json flagFile, a SHA-256): kept in the cache by their hash."""
	path = CACHE / "flags" / f"{CLIENT['flagFile']}.json"
	if not path.exists():
		raise SystemExit(f"board: the pinned flag file {path} is missing (board.py pin-flags snapshots the current one)")
	return path


def pin_flags():
	src = Path(os.environ["LOCALAPPDATA"]) / "Roblox" / "ClientSettings" / "StudioAppSettings.json"
	data = src.read_bytes()
	sha = hashlib.sha256(data).hexdigest()
	(CACHE / "flags").mkdir(parents=True, exist_ok=True)
	(CACHE / "flags" / f"{sha}.json").write_bytes(data)
	print(sha)


# The core script a GUI case's client starts: every one a player's client runs
CORE_SCRIPTS = "StarterScript"
# Flags a GUI case's client runs with besides the pinned ones. In the sim the top bar's free-trial tooltip throws (its
# translation keys are missing), and the top bar's error boundary (CoreScriptsErrorBoundary surface=TopBar) then
# draws no top bar at all: no menu button, no Unibar, TopbarInset from 0. With the tooltip off the top bar mounts as
# in a player's client (menu button and Unibar, TopbarInset from 164, 120 with chat off). A player not offered a free
# trial sees no tooltip either.
CORE_FLAGS = ("FFlagEnableFreeTrialTooltip=False;FFlagEnableActiveFreeTrialTooltip=False;"
	"FFlagEnableRedeemedFreeTrialTooltip=False;FFlagEnableFreeTrialTopBarChip=False")


class Session:
	"""One rendered client session through the session queue (shared, never exclusive), fed one job at a time; with
	`core`, the client runs Roblox's core scripts (a GUI case's session)."""

	def __init__(self, label, size, quality, sdir, core=False):
		self.dir = sdir
		sdir.mkdir(parents=True, exist_ok=True)
		w, h = size
		env = dict(os.environ)
		env["ROBLOX_SIM_STUDIO_EXE"] = str(STUDIOS / CLIENT["studioDir"] / "RobloxStudioBeta.exe")
		env["ROBLOX_SIM_FLAG_FILE"] = str(flag_file())
		env["ROBLOX_SIM_FLAG_OVERRIDES"] = f"DFIntDebugFRMQualityLevelOverride={quality}" + (f";{CORE_FLAGS}" if core else "")
		cmd = ["node", MACHINE["sessionQueue"], "run", "--kind", "sim", "--shared", "--who", f"r-object-board {label}", "--",
			MACHINE["simCli"], "session", str(HERE / "empty.rbxl"), "--rendered", "--clients", "1",
			"--resolution", f"{w}x{h}", "--render-quality-level", str(quality), "--identity", "8",
			"--session-dir", str(sdir / "sim"), "--startup-timeout", "600"]
		if CLIENT["assets"] == "network":
			# (the sim blocks the engine's own sockets by default: no texture pack, MaterialVariant map, sky or mesh
			# asset id would load, and the client would draw them flat or not at all)
			cmd.append("--allow-native-network")
		if core:
			# (a GUI case: the client runs Roblox's core scripts, as a player's does, with its GUI insets and own GUI)
			cmd += ["--core-scripts", CORE_SCRIPTS]
		self.log = open(sdir / "board-session.log", "a", encoding="utf-8")
		self.proc = subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=self.log, env=env,
			text=True, encoding="utf-8", bufsize=1)
		self.lines = queue.Queue()
		threading.Thread(target=self._read, daemon=True).start()
		self.ready = self._wait(lambda m: m.get("type") == "ready", 1800)
		warm = sdir / "jobs" / "warm.luau"
		warm.write_text((HERE / "warm-job.luau").read_text(encoding="utf-8").replace("__QUALITY__", str(quality)),
			encoding="utf-8")
		self.warm = extract(self.job(warm, 60))
		log(f"board: session {label} warm: {self.warm}")

	def _read(self):
		for line in self.proc.stdout:
			self.log.write("< " + line)
			self.log.flush()
			try:
				self.lines.put(json.loads(line))
			except ValueError:
				pass
		self.lines.put(None)

	def _wait(self, pred, timeout):
		end = time.time() + timeout
		while True:
			try:
				msg = self.lines.get(timeout=max(1, end - time.time()))
			except queue.Empty:
				raise RuntimeError(f"session {self.dir.name}: no reply in {timeout} s")
			if msg is None:
				raise RuntimeError(f"session {self.dir.name} ended (see {self.dir / 'board-session.log'})")
			if pred(msg):
				return msg

	def job(self, path, timeout=120):
		self.proc.stdin.write(json.dumps({"jobFile": str(path), "timeoutSeconds": timeout}) + "\n")
		self.proc.stdin.flush()
		msg = self._wait(lambda m: m.get("type") in ("result", "job", "completed", "failed", "error", "timeout")
			or "result" in m, timeout + 60)
		if msg.get("type") == "timeout":
			# (the sim recycles a client whose job passed its deadline, which ends a one-client session)
			raise RuntimeError(f"session {self.dir.name}: {msg.get('error') or 'job past its deadline'}")
		return msg

	def close(self):
		try:
			self.proc.stdin.write(json.dumps({"stop": True}) + "\n")
			self.proc.stdin.close()
		except OSError:
			pass
		try:
			self.proc.wait(timeout=300)
		except subprocess.TimeoutExpired:
			self.proc.kill()
		self.log.close()


# A case's client frame is the last of `frames` frames SETTLE_GAP apart, taken after its settle frames. The last two
# must agree (no more than SETTLE_SHARE of the pixels apart by more than 1/255): a client still changing would
# otherwise be read as r-object's error. A case that has not settled is kept but marked, and the board does not score it.
SETTLE_GAP = 30
SETTLE_SHARE = 0.001


def settle_delta(a_bmp, b_bmp):
	import numpy as np
	from PIL import Image
	a = np.asarray(Image.open(a_bmp).convert("RGB"), dtype=np.int16)
	b = np.asarray(Image.open(b_bmp).convert("RGB"), dtype=np.int16)
	d = np.abs(a - b).max(axis=2)
	return {"share": round(float((d > 1).mean()), 6), "max": int(d.max())}


def bmp_to_png(bmp, png):
	from PIL import Image
	Image.open(bmp).convert("RGB").save(png, optimize=False, compress_level=6)


def job_seconds(c):
	"""A case's deadline in the client: its frames at 3 a second, at least 120 s. The client draws only as fast as the
	PC lets it; with other sessions and renders running it was seen at ~8 frames a second, and a case of 660 settle
	frames took 92 s."""
	return max(120, 60 + (c["settle"] + (c["frames"] - 1) * SETTLE_GAP) // 3)


# A batch whose sessions die this many times stops the capture: the client itself is failing, not one case
SESSION_DEATHS = 3


def capture_batch(label, cases, take, size, quality, core=False, deaths=0):
	"""One fresh session takes `take` of every case given, in the order given (GUI cases with core scripts on). A case
	whose job ends its session (the sim recycles a client past the job's deadline) gets no frame this time, and a fresh
	session takes the cases after it. A capture run again tries that case again."""
	stamp = time.strftime("%Y%m%d-%H%M%S")
	sdir = RUNS.parent / "sessions" / f"{stamp}-{label}"
	jobs = sdir / "jobs"
	jobs.mkdir(parents=True, exist_ok=True)
	log(f"board: session {label}: {len(cases)} cases, take {take}, {size[0]}x{size[1]}, level {quality}"
		+ (f", core scripts {CORE_SCRIPTS}" if core else ""))
	s = Session(label, size, quality, sdir, core)
	done, failed, rest = 0, [], []
	try:
		for i, c in enumerate(cases):
			tag = f"c{i:05d}t{take}"
			job = jobs / f"{tag}.luau"
			job.write_text(client_job(c, tag), encoding="utf-8")
			try:
				msg = s.job(job, job_seconds(c))
			except RuntimeError as e:
				failed.append((c["group"], c["name"], str(e)[:400]))
				log(f"board: {c['group']}/{c['name']}: no frame, its session died: {e}")
				if deaths + 1 >= SESSION_DEATHS:
					raise RuntimeError(f"session {label}: {SESSION_DEATHS} sessions of this batch died; the client is "
						"failing, not one case") from e
				rest = cases[i + 1:]
				break
			reply = extract(msg)
			n = c["frames"]
			bmps = [sdir / "sim" / "captures" / f"{tag}-{k:05d}.bmp" for k in range(n)]
			bmp = bmps[-1]
			if not all(b.exists() for b in bmps):
				failed.append((c["group"], c["name"], json.dumps(msg)[:400]))
				log(f"board: {c['group']}/{c['name']}: no frame: {json.dumps(msg)[:300]}")
				continue
			d = ref_dir(c)
			d.mkdir(parents=True, exist_ok=True)
			bmp_to_png(bmp, d / f"take-{take}.png")
			meta = {"take": take, "session": sdir.name, "order": i, "reply": reply, "when": time.strftime("%Y-%m-%dT%H:%M:%S%z"),
				"client": CLIENT["build"], "quality": quality, "flagFile": CLIENT["flagFile"], "assets": CLIENT["assets"]}
			if core:
				meta["coreScripts"] = CORE_SCRIPTS
				meta["coreFlags"] = CORE_FLAGS
			if n >= 2:
				meta["settle"] = settle_delta(bmps[-2], bmps[-1])
				meta["settled"] = meta["settle"]["share"] <= SETTLE_SHARE
				if not meta["settled"]:
					log(f"board: {c['group']}/{c['name']}: client still changing at the last frame: {meta['settle']}")
			(d / f"take-{take}.json").write_text(json.dumps(meta, indent=1))
			for b in bmps:
				os.remove(b)
			done += 1
	finally:
		s.close()
	if rest:
		more, bad = capture_batch(f"{label}-r{deaths + 1}", rest, take, size, quality, core, deaths + 1)
		done += more
		failed += bad
	return done, failed


def extract(msg):
	for key in ("result", "value", "return", "output"):
		if key in msg:
			v = msg[key]
			if isinstance(v, str):
				try:
					return json.loads(v)
				except ValueError:
					return v
			return v
	return msg


def cmd_capture(a):
	"""Each batch's first and second takes sit side by side in the queue (the second runs the batch in reverse order),
	so with two sessions at once every round leaves a batch with both takes, ready to score. Takes past the second
	come after all of those, for one case in --extra-every (picked by its key)."""
	# (a batch is a fixed slice of the cases at one size and level, whatever is already captured, so a capture resumed
	# after a stop still finds each batch's two takes side by side)
	# (sessions hold cases of one size, level and core scripts: README.md "GUI cases")
	by = {}
	for c in all_cases(a.groups, a.per_group):
		by.setdefault((tuple(c["size"]), c["quality"], bool(c.get("gui"))), []).append(c)
	work = []
	for (size, quality, gui), cs in by.items():
		if a.limit:
			cs = cs[: a.limit]
		for k in range(0, len(cs), a.batch):
			batch = cs[k : k + a.batch]
			have = {c["key"]: {int(p.stem.split("-")[1]) for p in takes(c)} for c in batch}
			for t in range(1, a.takes + 1):
				need = [c for c in batch if t not in have[c["key"]] and (t <= 2 or int(c["key"], 16) % a.extra_every == 0)]
				if not need:
					continue
				need = need if t % 2 else list(reversed(need))
				label = f"q{quality}-{size[0]}x{size[1]}{'-gui' if gui else ''}-t{t}-{k // a.batch}"
				work.append(((t > 2, k, size, quality, gui, t), (label, need, t, size, quality, gui)))
	if not work:
		log("board: every case has its takes")
		return
	work = [w for _, w in sorted(work)]
	log(f"board: {sum(len(w[1]) for w in work)} takes to capture in {len(work)} sessions")
	failed = []
	with futures.ThreadPoolExecutor(max_workers=a.parallel) as pool:
		for done, bad in pool.map(lambda w: capture_batch(*w), work):
			failed += bad
	for g, n, why in failed:
		log(f"board: no frame for {g}/{n}: {why}")
	log(f"board: capture done, {len(failed)} without a frame")


# --- r-object -------------------------------------------------------------------------------------------------------

def run_dir(name):
	return RUNS / name


def r_object_env(c):
	"""r-object's environment for a case. A GUI case is drawn with r-interface (machine.json `rInterface`, an r-interface checkout, and `rInterfaceBin`,
	its built engine, so r-interface never builds itself) through an r-object service of its own (r-object keeps one per state dir, with the
	environment of the render that started it); any other case with no r-interface at all, so r-object draws no GUI of Roblox's."""
	env = dict(os.environ)
	env.setdefault("R_OBJECT_STORE", "0")
	state = env.get("R_OBJECT_STATE_DIR") or str(RUNS.parent / "r-object-state")
	for name in ("R_OBJECT_R_INTERFACE", "R_INTERFACE_HOME", "R_INTERFACE_BIN"):
		env.pop(name, None)
	if c.get("gui"):
		if not (MACHINE.get("rInterface") and MACHINE.get("rInterfaceBin")):
			raise SystemExit(f"board: {c['group']}/{c['name']} shows GUI, which r-object draws with r-interface: name an r-interface checkout and its "
				f"built engine as `rInterface` and `rInterfaceBin` in {CACHE / 'machine.json'}")
		env.update(R_OBJECT_R_INTERFACE=MACHINE["rInterface"], R_INTERFACE_BIN=MACHINE["rInterfaceBin"], R_OBJECT_STATE_DIR=state + "-gui")
	else:
		env["R_OBJECT_STATE_DIR"] = state
	env.setdefault("R_OBJECT_ROBLOX_CONTENT", str(STUDIOS / CLIENT["studioDir"] / "content"))
	if MACHINE.get("rEngine"):
		env.setdefault("R_OBJECT_R_ENGINE", MACHINE["rEngine"])
	return env


def gui_mismatch(c, guis):
	"""Why r-object's frame of a case cannot stand, as far as GUI goes, or None: a case not marked GUI whose world has GUI
	r-object skipped for want of r-interface (kit.shows_gui missed it) or that r-object drew any GUI on; a GUI case whose GUI r-object skipped.
	(Roblox's own GUI, "CoreGui", is skipped in every case drawn without r-interface.)"""
	skipped = [s for s in guis.get("skipped") or [] if s.get("path") != "CoreGui" and "r-interface" in (s.get("reason") or "")]
	if not c.get("gui"):
		if skipped:
			return (f"shows GUI r-object skipped ({', '.join(s.get('path', '?') for s in skipped[:4])}) but is not a GUI case: "
				"kit.shows_gui missed it, so give the case gui=True")
		if guis.get("drawn"):
			return f"r-object drew GUI ({', '.join(guis['drawn'][:4])}) in a case that is not a GUI case: is r-interface set in the environment?"
		return None
	if skipped:
		return f"a GUI case whose GUI r-object skipped: {json.dumps(skipped)[:300]}"
	return None


def render_case(c, r_object, out):
	d = out / c["group"]
	d.mkdir(parents=True, exist_ok=True)
	png = d / f"{c['key']}.png"
	script = d / f"{c['key']}.luau"
	ctx, place = r_object_side(c)
	text = r_object_script(c, ctx)
	cam = {"mode": "lookAt", "eye": c["camera"]["eye"], "target": c["camera"]["target"], "fov": c["camera"]["fov"]}
	vdir = d / c["key"]
	args = ["--camera", json.dumps(cam), "--size", f"{c['size'][0]}x{c['size'][1]}@1", "--quality", str(c["quality"])]
	if c.get("time") is not None:
		args += ["--time", repr(c["time"])]
	args += lighting_sets(c)
	# r-object's side of a case is not all in its key (the script's chrome, the playback sets), so a frame is drawn again
	# when what r-object would be given now differs from what it was given then
	given = d / f"{c['key']}.given.json"
	now = {"script": text, "args": args, "place": place or ""}
	env = r_object_env(c)
	if c.get("gui"):
		now["r_interface"] = [env["R_OBJECT_R_INTERFACE"], env["R_INTERFACE_BIN"]]
	if png.exists() and given.exists() and json.loads(given.read_text(encoding="utf-8")) == now:
		return c, None
	for old in (png, given, d / f"{c['key']}.errors.json"):
		old.unlink(missing_ok=True)
	script.write_text(text, encoding="utf-8")
	cmd = [r_object, "render", str(script), *args, "--out", str(vdir), "--json"]
	if place:
		(d / f"{c['key']}.materials.rbxlx").write_text(place, encoding="utf-8")
		cmd += ["--materials-from", str(d / f"{c['key']}.materials.rbxlx")]
	p = subprocess.run(cmd, capture_output=True, text=True, encoding="utf-8", errors="replace", env=env)
	(d / f"{c['key']}.log").write_text(p.stdout + "\n" + p.stderr, encoding="utf-8")
	try:
		res = json.loads(p.stdout.strip().splitlines()[-1])
		wrong = gui_mismatch(c, res.get("guis") or {})
		if wrong:
			return c, wrong
		view = Path(res["views"][0]["file"])
		view = view if view.is_absolute() else Path(res.get("out", vdir)).parent / view
		if not view.exists():
			view = vdir / view.name
		script_errors = (res.get("script") or {}).get("errors") or []
		shutil.copyfile(view, png)
		if script_errors:
			(d / f"{c['key']}.errors.json").write_text(json.dumps(script_errors, indent=1))
		given.write_text(json.dumps(now), encoding="utf-8")
		return c, None
	except Exception as err:  # noqa: BLE001 - r-object's failure is the case's result
		return c, f"r-object failed ({p.returncode}): {(p.stderr or p.stdout)[-400:]}"


def cmd_render(a):
	out = run_dir(a.run)
	cases = all_cases(a.groups, a.per_group)
	if a.limit:
		cases = cases[: a.limit]
	fails = {}
	t0 = time.time()
	with futures.ThreadPoolExecutor(max_workers=a.parallel) as pool:
		for c, err in pool.map(lambda c: render_case(c, a.r_object, out), cases):
			if err:
				fails[f"{c['group']}/{c['name']}"] = err
				log(f"board: {c['group']}/{c['name']}: {err}")
	(out / "render-failures.json").write_text(json.dumps(fails, indent=1))
	log(f"board: rendered {len(cases)} cases in {time.time() - t0:.0f} s, {len(fails)} failed")


# --- scoring ---------------------------------------------------------------------------------------------------

NEAR_SHARE = 0.001
NEAR_LEVELS = 3


def load_rgb(path):
	import numpy as np
	from PIL import Image
	return np.asarray(Image.open(path).convert("RGB"), dtype=np.int16)


def grow_max(a, r):
	"""Each value the largest within r pixels of it (a square; the edges held)."""
	import numpy as np
	h, w = a.shape
	pad = np.pad(a, r, mode="edge")
	out = a.copy()
	for dy in range(2 * r + 1):
		for dx in range(2 * r + 1):
			np.maximum(out, pad[dy:dy + h, dx:dx + w], out=out)
	return out


def tile_starts(n, size):
	"""Where the tiles of `size` start along n px: every `size`, the last against the far edge (one tile when n is
	smaller)."""
	if n <= size:
		return [0]
	t = list(range(0, n - size + 1, size))
	return t if t[-1] == n - size else t + [n - size]


def integral(a):
	"""The summed-area table of a 2-D array (one row and column of zeros before it)."""
	import numpy as np
	out = np.zeros((a.shape[0] + 1, a.shape[1] + 1), dtype=np.int64)
	out[1:, 1:] = a.astype(np.int64).cumsum(0).cumsum(1)
	return out


def box_sum(sums, y0, y1, x0, x1):
	return int(sums[y1, x1] - sums[y0, x1] - sums[y1, x0] + sums[y0, x0])


def calibration_half(key):
	"""1 for the half of the scenes held out of the rule's calibration, 0 for the half it was fitted on."""
	return int(hashlib.sha1(key.encode()).hexdigest(), 16) % 2


def tile_tests(frames, dists, past, spread):
	"""The rule's two tests in every tile (README.md "The rule"): `dists` are the frame's channel distances to each take,
	`past` its pixels past the floor that count, `spread` the client's own. Returns the tiles as (x0, y0, x1, y1), the
	ones that hold too many pixels past the floor and the ones too far from the takes, each as (tile, figure, limit)."""
	import numpy as np
	h, w = past.shape
	ys, xs = tile_starts(h, TILE), tile_starts(w, TILE)
	boxes = [[(x, y, min(x + TILE, w), min(y + TILE, h)) for x in xs] for y in ys]
	pasts, noisy = integral(past), integral(spread > 1)
	mine = [integral(d) for d in dists]
	pair = {}
	for i in range(len(frames)):
		for j in range(i + 1, len(frames)):
			pair[(i, j)] = pair[(j, i)] = integral(np.abs(frames[i] - frames[j]).max(axis=2))
	own = np.zeros((len(ys), len(xs)))
	for a, row in enumerate(boxes):
		for b, (x0, y0, x1, y1) in enumerate(row):
			n = (y1 - y0) * (x1 - x0)
			own[a, b] = max(min(box_sum(pair[(i, j)], y0, y1, x0, x1) for j in range(len(frames)) if j != i)
				for i in range(len(frames))) / n
	own = grow_max(own, 1)
	crowded, far = [], []
	for a, row in enumerate(boxes):
		for b, (x0, y0, x1, y1) in enumerate(row):
			n = (y1 - y0) * (x1 - x0)
			count = box_sum(pasts, y0, y1, x0, x1)
			if count:
				X0, Y0, X1, Y1 = max(0, x0 - TILE), max(0, y0 - TILE), min(w, x1 + TILE), min(h, y1 + TILE)
				allowed = COUNT_K * box_sum(noisy, Y0, Y1, X0, X1) * n / ((Y1 - Y0) * (X1 - X0)) + COUNT_C
				if count > allowed:
					crowded.append(((x0, y0, x1, y1), count, allowed))
			dist = min(box_sum(m, y0, y1, x0, x1) for m in mine) / n
			allowed = DIST_K * own[a, b] + DIST_A
			if dist > allowed:
				far.append(((x0, y0, x1, y1), dist, allowed))
	return [t for row in boxes for t in row], crowded, far


# The rule's constants are fitted on the client's own takes (README.md "Calibration"): the client's take 3 of half the
# scenes (calibration_half 0), scored against its takes 1 and 2 exactly as r-object's frame is, had to match at least
# 97.5 % of them, and of the settings that did these pass the fewest of r-object's frames. On the other half, held out of
# the fit, that take matched 96.2 %.
# A pixel's noise floor: the largest channel difference between the client's takes within FLOOR_REACH px of it, at
# least 1/255 (one take's edge or speck can sit a pixel off another's).
FLOOR_REACH = 1
# The frame is judged in tiles of TILE px, the last row and column of them against the far edge.
TILE = 64
# A tile may hold at most COUNT_K pixels past the floor for each pixel whose takes differ by more than 1/255 (per tile,
# counted over the 3 x 3 tiles around it), plus COUNT_C: the client places its specks, stars and texture edges anew in
# each session, so a third take lands past the first two's floor about as often as they differ from each other.
COUNT_K = 3.0
COUNT_C = 16
# A tile's mean distance to the nearest take may be at most DIST_K x the client's own (each take's mean distance to its
# nearest other take, the largest of them, and the largest of the 3 x 3 tiles around it) plus DIST_A levels: a frame a
# little off everywhere can stay within the floor at most pixels, and fails this.
DIST_K = 1.5
DIST_A = 2.0
# Past this share of pixels whose takes differ, the client does not repeat itself closely enough for each pixel to be
# held to its floor (README.md "When the client varies"): the client places some 2022 material textures anew in every
# session (take 2 is take 1 shifted), so the floor covers most of a textured floor and r-object would match with any pattern.
# Such a scene is decided window by window (fit_windows). Measured: the textured materials 5.8-96 %, everything else at
# most 3.9 % (quality/glass).
VARIES_SHARE = 0.05
# The windows a varying scene is cut into, in px, and the share of a window's pixels that must vary for it to be judged.
FIT_WIN = 48
FIT_JUDGED = 0.05
# A window fails when r-object's fit is worse than FIT_K times the client's own fit plus FIT_A levels. A scene matches when
# at most FIT_FAILING of its windows fail, the median of r-object's fit over the client's own is at most FIT_MEDIAN, and
# its tiles pass (the count test outside the judged windows). FIT_K is the calibration's (above): at 1.5 the client's
# third take failed 18 of the varying scenes it was tried on.
FIT_K = 3.0
FIT_A = 2.0
FIT_FAILING = 0.1
FIT_MEDIAN = 1.2
# Past this median own fit (RMS levels) the client's takes do not fit each other at any shift: they show different
# things (a cube that wins in one session and loses in the next measured 87-111), and pixels cannot decide the scene: it
# `varies`. A texture placed anew, even on a ball or per tile, measured at most 54.
FIT_OWN_MAX = 64.0
LUMA = (0.299, 0.587, 0.114)


class FitFrame:
	"""A frame as the window search needs it: colour, grey, the grey's FFT and the sum of squared grey under every
	window, and its windows' FFTs as they are asked for."""

	def __init__(self, rgb):
		import numpy as np
		self.rgb = rgb.astype(np.float64)
		self.g = self.rgb @ np.array(LUMA)
		h, w = self.g.shape
		self.shape = (h, w)
		sq = np.zeros((h + 1, w + 1))
		sq[1:, 1:] = (self.g ** 2).cumsum(0).cumsum(1)
		y, x = np.arange(h - FIT_WIN + 1)[:, None], np.arange(w - FIT_WIN + 1)[None, :]
		self.win_sq = sq[y + FIT_WIN, x + FIT_WIN] - sq[y, x + FIT_WIN] - sq[y + FIT_WIN, x] + sq[y, x]
		self.fft = np.fft.rfft2(self.g)
		self.windows = {}

	def window(self, y, x):
		import numpy as np
		if (y, x) not in self.windows:
			t = self.g[y:y + FIT_WIN, x:x + FIT_WIN]
			self.windows[(y, x)] = (np.conj(np.fft.rfft2(t, s=self.shape)), float((t ** 2).sum()))
		return self.windows[(y, x)]


def best_fit(src, y, x, dst):
	"""The RMS colour difference between src's window at (y, x) and the place in dst where its grey fits best (the least
	squared difference at any shift, by FFT correlation)."""
	import numpy as np
	tf, tsq = src.window(y, x)
	corr = np.fft.irfft2(dst.fft * tf, s=dst.shape)
	vh, vw = dst.win_sq.shape
	by, bx = divmod(int(np.argmin(dst.win_sq - 2 * corr[:vh, :vw] + tsq)), vw)
	d = src.rgb[y:y + FIT_WIN, x:x + FIT_WIN] - dst.rgb[by:by + FIT_WIN, bx:bx + FIT_WIN]
	return float(np.sqrt((d ** 2).mean()))


def fit_windows(frames, r, varying):
	"""Each judged window of a varying scene as (x, y, r-object's fit, the client's own fit): r-object's window looked up in every
	take, the best of them, and each take's window looked up in the others, the worst take's best."""
	import numpy as np

	def starts(n):
		s = list(range(0, n - FIT_WIN + 1, FIT_WIN))
		return s if s[-1] == n - FIT_WIN else s + [n - FIT_WIN]

	h, w = varying.shape
	if h < FIT_WIN or w < FIT_WIN:
		return []
	takes = [FitFrame(f) for f in frames]
	rf = FitFrame(r)
	out = []
	for y in starts(h):
		for x in starts(w):
			if varying[y:y + FIT_WIN, x:x + FIT_WIN].mean() < FIT_JUDGED:
				continue
			own = max(min(best_fit(t, y, x, o) for o in takes if o is not t) for t in takes)
			fit = min(best_fit(rf, y, x, t) for t in takes)
			out.append((x, y, fit, own))
			# (a window's FFT is the size of the whole frame and serves its own place alone: kept for every window, a
			# case's would take most of a gigabyte)
			for f in (*takes, rf):
				f.windows.pop((y, x), None)
	return out


def score_case(c, run, held=None):
	import numpy as np
	tk, png = sides(c, run, held)
	out = {"group": c["group"], "name": c["name"], "key": c["key"], "takes": len(tk), "size": list(c["size"]), "quality": c["quality"]}
	if len(tk) < 2:
		out["status"] = "uncaptured"
		return out
	moving = [t.stem for t in tk if not json.loads(t.with_suffix(".json").read_text()).get("settled", True)]
	if moving:
		# (the case needs more settle frames, or frames=1 if what it shows never stops moving)
		out.update(status="unsettled", reason=f"the client was still changing at its last frame ({', '.join(moving)})")
		return out
	errs = run / c["group"] / f"{c['key']}.errors.json"
	if held is not None and not png.exists():
		out.update(status="uncaptured", reason=f"no client take {held}")
		return out
	if not png.exists():
		out.update(status="differs", reason="r-object drew nothing (render failed)")
		return out
	frames = [load_rgb(p) for p in tk]
	h, w, _ = frames[0].shape
	r = load_rgb(png)
	if r.shape != frames[0].shape:
		out.update(status="differs", reason=f"r-object drew {r.shape[1]}x{r.shape[0]}, the client {w}x{h}")
		return out
	spread = np.zeros((h, w), dtype=np.int16)
	for i in range(len(frames)):
		for j in range(i + 1, len(frames)):
			spread = np.maximum(spread, np.abs(frames[i] - frames[j]).max(axis=2))
	floor = np.maximum(grow_max(spread, FLOOR_REACH), 1)
	dists = [np.abs(r - f).max(axis=2) for f in frames]
	d = np.min(np.stack(dists), axis=0)
	past = d > floor
	n = h * w
	client_share = float((spread > 1).sum()) / n
	past_share = float(past.sum()) / n
	d0 = dists[0]
	at = np.unravel_index(int(np.argmax(d - floor)), d.shape)
	out.update({
		"size": [w, h],
		"clientShare": round(client_share, 6),
		"clientMax": int(spread.max()),
		"pastShare": round(past_share, 6),
		"pastPixels": int(past.sum()),
		"within2": round(float((d0 <= 2).sum()) / n, 6),
		"within8": round(float((d0 <= 8).sum()) / n, 6),
		"maxDiff": int(d.max()),
		"maxPast": int((d - floor).max()),
		"maxAt": [int(at[1]), int(at[0])],
	})
	# (a varying scene, README.md "When the client varies": inside a judged window the fit decides, not the count of
	# pixels, as two takes can agree there by chance)
	judged = np.zeros((h, w), dtype=bool)
	fit_fails = False
	if client_share > VARIES_SHARE:
		fits = fit_windows(frames, r, spread > 1)
		if not fits:
			out.update(status="varies", reason="the client's takes differ on most pixels, and the frame is too small to "
				"compare in windows")
			return out
		ratio = np.array([f / max(o, 0.5) for _, _, f, o in fits])
		own = float(np.median([o for _, _, _, o in fits]))
		failing = [(x, y) for x, y, f, o in fits if f > FIT_K * o + FIT_A]
		out["fit"] = {"windows": len(fits), "failing": len(failing), "median": round(float(np.median(ratio)), 3),
			"worst": round(float(ratio.max()), 3), "own": round(own, 2)}
		out["_windows"] = fits  # (for frame_images; not written out)
		if own > FIT_OWN_MAX:
			out.update(status="varies", reason=f"the client's takes do not fit each other at any shift (RMS {own:.0f}/255 "
				"at the median window): pixels cannot decide this scene")
			return out
		for x, y, _, _ in fits:
			judged[y:y + FIT_WIN, x:x + FIT_WIN] = True
		fit_fails = len(failing) > FIT_FAILING * len(fits) or out["fit"]["median"] > FIT_MEDIAN
	tiles, crowded, far = tile_tests(frames, dists, past & ~judged, spread)
	out["tiles"] = {"size": TILE, "count": len(tiles), "crowded": len(crowded), "far": len(far)}
	if crowded:
		_, count, allowed = max(crowded, key=lambda t: t[1] - t[2])
		out["tiles"]["mostPast"] = [count, round(allowed, 1)]
	if far:
		_, dist, allowed = max(far, key=lambda t: t[1] - t[2])
		out["tiles"]["furthest"] = [round(dist, 2), round(allowed, 2)]
	# (what the page's difference shows red, and where it crops to: r-object's pixels past the floor in the tiles that fail)
	bad = np.zeros((h, w), dtype=bool)
	for (x0, y0, x1, y1), _, _ in crowded + far:
		bad[y0:y1, x0:x1] = True
	out["_bad"] = bad & past  # (for frame_images; not written out)
	if "fit" in out:
		for x, y, f, o in out["_windows"]:
			if f > FIT_K * o + FIT_A:
				bad[y:y + FIT_WIN, x:x + FIT_WIN] = True
	if bad.any():
		ys, xs = np.nonzero(bad)
		out["region"] = [int(xs.min()), int(ys.min()), int(xs.max()) + 1, int(ys.max()) + 1]
	tol = c.get("tolerance")
	if not crowded and not far and not fit_fails:
		out["status"] = "matches"
	elif tol and "fit" not in out and past_share <= tol.get("share", 0) and out["maxPast"] <= tol.get("levels", 255):
		out["status"] = "tolerated"
		out["tolerance"] = tol
	else:
		out["status"] = "differs"
		out["near"] = "fit" not in out and (past_share < NEAR_SHARE or out["maxPast"] <= NEAR_LEVELS)
	if errs.exists():
		out["rObjectErrors"] = json.loads(errs.read_text())[:3]
	return out


# The page's frames are lossy WebP at this quality, for looking at: the verdicts come from the lossless frames.
FRAME_QUALITY = 85
# A case that differs shows its frames cropped to this much of the picture at most, at native pixels: the window
# holding the most pixels past the floor (the whole region when it fits).
CROP = (320, 180)


def crop_window(past, w, h):
	"""(x, y, cw, ch): the crop of a w x h frame that shows the most of `past`, at most CROP in size."""
	import numpy as np
	cw, ch = min(w, CROP[0]), min(h, CROP[1])
	if not past.any():
		return (w - cw) // 2, (h - ch) // 2, cw, ch
	ys, xs = np.nonzero(past)
	x0, y0, x1, y1 = int(xs.min()), int(ys.min()), int(xs.max()) + 1, int(ys.max()) + 1
	if x1 - x0 <= cw and y1 - y0 <= ch:
		x = min(max((x0 + x1 - cw) // 2, 0), w - cw)
		y = min(max((y0 + y1 - ch) // 2, 0), h - ch)
		return x, y, cw, ch
	sat = np.zeros((h + 1, w + 1), dtype=np.int64)
	sat[1:, 1:] = past.astype(np.int64).cumsum(0).cumsum(1)
	counts = sat[ch:, cw:] - sat[:-ch, cw:] - sat[ch:, :-cw] + sat[:-ch, :-cw]
	y, x = np.unravel_index(int(np.argmax(counts)), counts.shape)
	return int(x), int(y), cw, ch


def frame_images(c, run, res, folder, held=None):
	"""The page's frames of a case, written under `folder` as <group>/<case>.<side>.webp: for a case that matches the
	client's frame; for one that differs the client's frame, r-object's and their difference (grey where r-object is within the
	client's noise floor, red where it is past it, brighter by how far, x4 so 1/255 steps show), cropped alike to
	where they differ most. Returns their entries for the results."""
	import numpy as np
	from PIL import Image
	tk, png = sides(c, run, held)
	a = load_rgb(tk[0])
	h, w, _ = a.shape
	shown = [("client", "Roblox client", a)]
	box = (0, 0, w, h)
	if res["status"] != "matches" and png.exists():
		r = load_rgb(png)
		if r.shape == a.shape:
			frames = [load_rgb(p) for p in tk]
			d = np.min(np.stack([np.abs(r - f).max(axis=2) for f in frames]), axis=0)
			past = res.get("_bad")
			past = np.zeros((h, w), dtype=bool) if past is None else past.copy()
			level = np.clip(d * 4, 0, 255).astype(np.uint8)
			caption = "Difference (x4; red: past the client's noise floor, in the tiles that fail)"
			if "_windows" in res:
				# (a varying scene: each judged window grey by r-object's fit over its limit, red where it fails)
				for x, y, fit, own in res["_windows"]:
					over = fit / (FIT_K * own + FIT_A)
					level[y:y + FIT_WIN, x:x + FIT_WIN] = min(255, int(160 * over))
					if over > 1:
						past[y:y + FIT_WIN, x:x + FIT_WIN] = True
				caption = ("Difference (x4; red: past the floor in the tiles that fail; where the client varies, each "
					"window by r-object's fit over its limit, red past it)")
			heat = np.stack([level, level, level], axis=2)
			heat[past] = np.stack([np.maximum(level[past], 96), level[past] // 5, level[past] // 5], axis=1)
			shown += [("r-object", "r-object", r), ("difference", caption, heat)]
			x, y, cw, ch = crop_window(past, w, h)
			box = (x, y, x + cw, y + ch)
	x0, y0, x1, y1 = box
	where = "" if box == (0, 0, w, h) else f", pixels {x0}-{x1} by {y0}-{y1} of {w}x{h}"
	out = []
	for side, caption, img in shown:
		rel = f"{c['group']}/{frame_stem(c['name'])}.{side}.webp"
		dest = folder / rel
		dest.parent.mkdir(parents=True, exist_ok=True)
		Image.fromarray(img[y0:y1, x0:x1].astype(np.uint8)).save(dest, quality=FRAME_QUALITY, method=6)
		out.append({"src": rel, "caption": caption + where, "width": x1 - x0, "height": y1 - y0})
	return out


# A case the board cannot score: the client has no two takes of it, was still changing when they were taken, or its
# takes differ too widely for pixels to decide it.
UNSCORED = ("uncaptured", "unsettled", "varies")


# Cases scored at once
SCORE_THREADS = min(8, os.cpu_count() or 1)


def cmd_score(a):
	if a.client_take and (a.write or a.frames):
		raise SystemExit("board: --client-take tests the rule on the client; it writes no board.json or frames")
	run = run_dir(a.run)
	groups = load_groups(a.groups, a.per_group)

	def one(item):
		title, c = item
		res = score_case(c, run, a.client_take)
		res["title"] = title
		if a.frames and res["status"] not in UNSCORED:
			res["frames"] = frame_images(c, run, res, HERE / "frames", a.client_take)
		res.pop("_windows", None)
		res.pop("_bad", None)
		return res

	# (on threads: a varying scene's window search is FFTs, which numpy runs without the GIL)
	with futures.ThreadPoolExecutor(max_workers=SCORE_THREADS) as pool:
		results = list(pool.map(one, [(title, c) for _, title, cases in groups for c in cases]))
	by = {}
	for r in results:
		by.setdefault(r["group"], []).append(r)
	for gid, rs in by.items():
		scored = [r for r in rs if r["status"] not in UNSCORED]
		m = sum(r["status"] == "matches" for r in scored)
		log(f"{gid:24s} {m:4d} / {len(scored):4d} match ({len(rs) - len(scored)} uncaptured, unsettled or varying)")
	scored = [r for r in results if r["status"] not in UNSCORED]
	m = sum(r["status"] == "matches" for r in scored)
	log(f"{'all':24s} {m:4d} / {len(scored):4d} match")
	out = Path(a.out) if a.out else run / "scores.json"
	doc = {"schema": SCHEMA, "run": a.run, "client": CLIENT, **({"heldTake": a.client_take} if a.client_take else {}), "cases": results}
	out.write_text(json.dumps(doc, indent=1))
	if a.write:
		if a.frames:
			# (a frame no case shows any more goes, so the folder holds exactly what board.json names)
			named = {f["src"] for r in results for f in r.get("frames", [])}
			for path in (HERE / "frames").rglob("*.webp"):
				if path.relative_to(HERE / "frames").as_posix() not in named:
					os.remove(path)
		board = {"schema": SCHEMA, "r_object": a.r_object_sha or "", "measured": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
			"client": {k: CLIENT[k] for k in ("build", "studio", "flagFile")}, "rule": RULE,
			"groups": [{"id": gid, "title": title} for gid, title, _ in groups], "cases": [
				{k: r[k] for k in r if k not in ("title",)} for r in results]}
		if a.client_check:
			board["clientCheck"] = client_check(Path(a.client_check), results)
		(HERE / "board.json").write_text(json.dumps(board, indent=0, separators=(",", ":")) + "\n", encoding="utf-8")
	log(f"board: scores in {out}")


RULE = ("A scene matches when r-object differs from the Roblox client no more than the client differs from itself. Each "
	"scene is captured in fresh client sessions, the second running the scenes in reverse order. A pixel's noise floor "
	f"is the largest channel difference between the client's takes within {FLOOR_REACH} px of it, at least 1/255. In "
	f"every {TILE} px tile, r-object may have at most {COUNT_K:g} pixels further than the floor from the nearest take for "
	"each pixel whose takes differ by more than 1/255 (counted over the 3 x 3 tiles around it), plus "
	f"{COUNT_C}, and its mean distance to the nearest take may be at most {DIST_K:g} times the client's own, plus "
	f"{DIST_A:g}/255. Where the client places textures anew in each session (its takes differ on more than "
	f"{VARIES_SHARE * 100:g} % of the pixels), r-object's {FIT_WIN} px windows must also fit the takes at some shift: at "
	f"most {FIT_FAILING * 100:g} % of them worse than {FIT_K:g} times the client's own fit plus {FIT_A:g}/255, the "
	f"median at most {FIT_MEDIAN:g} times. These constants are fitted on the client's own third take of half the "
	"scenes.")


def client_check(path, results):
	"""The rule tried on the client itself (README.md "Tried on the client"): a score --client-take file of these cases,
	as how many scenes with that take it matches and how many more of them sit near the floor, over every scene with
	that take and over the half held out of the rule's calibration (calibration_half)."""
	doc = json.loads(path.read_text())
	keys = {(r["group"], r["name"]): r["key"] for r in results}
	held = [r for r in doc["cases"] if keys.get((r["group"], r["name"])) == r["key"] and r["status"] not in UNSCORED]
	if not doc.get("heldTake") or len(held) < 100:
		raise SystemExit(f"board: {path} scores {len(held)} of these scenes with a held client take: run score --client-take again")

	def counts(rs):
		return {"scored": len(rs), "matches": sum(r["status"] == "matches" for r in rs),
			"near": sum(r["status"] == "differs" and bool(r.get("near")) for r in rs)}

	return {"take": doc["heldTake"], **counts(held), "heldOut": counts([r for r in held if calibration_half(r["key"])])}


# The frame paths the parity page takes (tools/parity-page/render.mjs FRAME_SRC), and a scene name made into one: a
# character outside them is written as _<hex>_, so corridor-exposure+1 and corridor-exposure-1 stay apart.
FRAME_SRC = re.compile(r"(?:[A-Za-z0-9][A-Za-z0-9_.-]*/)*[A-Za-z0-9][A-Za-z0-9_.-]*\.(?:webp|png|jpg)")


def frame_stem(name):
	return re.sub(r"[^A-Za-z0-9_.-]", lambda m: f"_{ord(m.group()):x}_", name)


def cmd_check(a):
	"""Refuses a board.json that is not for the cases as they are: CI runs this before it builds the page."""
	board = json.loads((HERE / "board.json").read_text(encoding="utf-8"))
	have = {(r["group"], r["name"]): r["key"] for r in board["cases"]}
	want = {(c["group"], c["name"]): c["key"] for c in all_cases()}
	missing = sorted(set(want) - set(have))
	extra = sorted(set(have) - set(want))
	stale = sorted(k for k in set(want) & set(have) if want[k] != have[k])
	for label, keys in (("not measured", missing), ("no longer a case", extra), ("changed since measured", stale)):
		if keys:
			print(f"board: {len(keys)} cases {label}: {', '.join('/'.join(k) for k in keys[:8])}", file=sys.stderr)
	if missing or extra or stale:
		raise SystemExit("board: tools/board/board.json is not for these cases: run the board again (tools/board/README.md)")
	frames = HERE / "frames"
	absent = [f["src"] for r in board["cases"] for f in r.get("frames", []) if not (frames / f["src"]).is_file()]
	if absent:
		raise SystemExit(f"board: {len(absent)} frames board.json names are not in tools/board/frames: {absent[:5]}")
	bad = [f["src"] for r in board["cases"] for f in r.get("frames", []) if not FRAME_SRC.fullmatch(f["src"])]
	if bad:
		raise SystemExit(f"board: {len(bad)} frame paths the parity page refuses: {bad[:5]}")
	print(f"board: board.json is for these {len(want)} cases")


def cmd_list(a):
	n = 0
	for gid, title, cases in load_groups(a.groups):
		have = sum(len(takes(c)) >= 2 for c in cases)
		log(f"{gid:24s} {len(cases):4d} cases, {have:4d} captured  ({title})")
		n += len(cases)
	log(f"{'all':24s} {n:4d} cases")


def main():
	p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
	sub = p.add_subparsers(dest="cmd", required=True)
	for name in ("list", "capture", "render", "score", "check", "pin-flags"):
		s = sub.add_parser(name)
		s.add_argument("--groups", type=lambda v: set(v.split(",")), default=None)
		s.add_argument("--limit", type=int, default=0)
		s.add_argument("--per-group", type=int, default=0, help="only every k-th case of each group, this many")
		s.add_argument("--run", default="main")
		if name == "capture":
			s.add_argument("--takes", type=int, default=2)
			s.add_argument("--parallel", type=int, default=2)
			s.add_argument("--batch", type=int, default=200)
			s.add_argument("--extra-every", type=int, default=1, help="takes past the second for one case in this many")
		if name == "render":
			s.add_argument("--r-object", required=True)
			s.add_argument("--parallel", type=int, default=2)
		if name == "score":
			s.add_argument("--frames", action="store_true")
			s.add_argument("--write", action="store_true")
			s.add_argument("--out")
			s.add_argument("--r-object-sha")
			s.add_argument("--client-take", type=int, help="score this client take against the others, as r-object would be")
			s.add_argument("--client-check", help="with --write: a --client-take scores file, shown on the page as the rule tried on the client")
	a = p.parse_args()
	if a.cmd == "pin-flags":
		return pin_flags()
	{"list": cmd_list, "capture": cmd_capture, "render": cmd_render, "score": cmd_score, "check": cmd_check}[a.cmd](a)


if __name__ == "__main__":
	main()
