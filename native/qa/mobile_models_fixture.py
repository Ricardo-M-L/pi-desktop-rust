"""An isolated registry containing searchable names and a model ID with a slash."""
import json


def install(agent):
    path = agent / "models.json"
    document = json.loads(path.read_text())
    models = document["providers"]["mock"]["models"]
    for model_id, name in [
        ("atlas/reasoning", "Atlas Reasoning"), ("atlas/mini", "Atlas Mini"),
        ("birch/code", "Birch Code"), ("birch/large", "Birch Large"),
        ("cedar", "Cedar"), ("lumen", "Lumen"), ("orion", "Orion"),
        ("willow", "Willow"),
    ]:
        models.append({**models[0], "id": model_id, "name": name, "reasoning": True})
    path.write_text(json.dumps(document))
