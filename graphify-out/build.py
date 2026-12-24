from pathlib import Path
from subprocess import check_output

from graphify.analyze import god_nodes, surprising_connections, suggest_questions
from graphify.build import build_from_json
from graphify.cluster import cluster, score_all
from graphify.detect import CODE_EXTENSIONS
from graphify.export import to_html, to_json
from graphify.extract import extract
from graphify.report import generate

output = Path("graphify-out")
paths = check_output(["git", "ls-files", "-z", "-c", "-o", "--exclude-standard"]).decode()
files = [p for p in map(Path, paths.split("\0")) if p.suffix in CODE_EXTENSIONS
         and p.is_file() and not p.is_symlink() and not p.parts[0].startswith(".")
         and p.parts[0] != output.name]
data = extract(files)
graph = build_from_json(data)
groups = cluster(graph)
labels = {i: f"Community {i}" for i in groups}
stats = {"total_files": len(files), "total_words": sum(len(p.read_bytes().split()) for p in files)}
report = generate(graph, groups, score_all(graph, groups), labels, god_nodes(graph),
                  surprising_connections(graph, groups), stats, {"input": 0, "output": 0},
                  ".", suggested_questions=suggest_questions(graph, groups, labels))
(output / "GRAPH_REPORT.md").write_text(report)
to_json(graph, groups, str(output / "graph.json"))
to_html(graph, groups, str(output / "graph.html"), community_labels=labels)
