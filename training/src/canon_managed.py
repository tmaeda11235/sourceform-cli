"""Recreate the managed Canon v1 inventory from pinned upstream inputs only."""
import hashlib
from urllib.request import urlopen

import numpy as np

if __package__:
    from .canon_weights import CHECKPOINTS, acoustic_network, load_network, pinned
else:
    from canon_weights import CHECKPOINTS, acoustic_network, load_network, pinned


CANON = "https://huggingface.co/Canon/nnsvs-wavehax-base/resolve/664c78067f6a836439368680297708e13b04602c/"
ETK = "https://raw.githubusercontent.com/oatsu-gh/enunu_training_kit/v2.0.0/hed/jp_etk_002.hed"


# Canon 664c780 LFS hashes. Read raw numeric runs, not joblib objects.
INPUT_TIMING = "62514cb6cb106b5bdb3603a171fec6595cb3471631aaacffc32e6d7ebfed284e"
SCALERS = {
    "timelag": (INPUT_TIMING, "9b434891b360b9a458aae93f5c144fcc744fd947067080788a4c686e01ae14a1"),
    "duration": (INPUT_TIMING, "489dfc7fe1948eab1a447930534fa0f84501d35fbbc9e87a72b35efdd7601f64"),
    "acoustic": ("327c417edb48286441d81c7dbff55ed6162da08d41c7374d3f5a11c4856c23cc",
                 "aa0ed05d3db93798eb18e7f69f79097b635f5510509bf2915fc8f81a5b332e6d"),
}


def fetch_inputs(root, pins):
    """Fetch only the 11 inputs for the release builder. Never update a previous folder."""
    folder = "nnsvs_premium_acoustic_base_v1"
    files = {"jp_etk_002.hed": pins["qst.hed"], f"{folder}/acoustic/model.yaml": pins["acoustic_model.yaml"]}
    for stage, digest in CHECKPOINTS.items():
        files[f"{folder}/{stage}/model.pth"] = digest
        for side, pin in zip(("in", "out"), SCALERS[stage], strict=True):
            files[f"{folder}/scalers/{side}_{stage}_scaler.joblib"] = pin
    root.mkdir()
    for name, digest in files.items():
        with urlopen(ETK if name == "jp_etk_002.hed" else CANON + name, timeout=120) as response:
            data = response.read()
        if hashlib.sha256(data).hexdigest() != digest:
            raise ValueError(f"Unexpected SHA256: {name}")
        target = root / name
        target.parent.mkdir(parents=True, exist_ok=True)
        with target.open("xb") as output:
            output.write(data)


def extract_scalers(root, dest, pins, *, training=False):
    scaler_dir = root / "nnsvs_premium_acoustic_base_v1/scalers"
    for stage, (input_hash, output_hash) in SCALERS.items():
        acoustic = stage == "acoustic"
        for side, digest, dtype, count, offsets in [
            ("in", input_hash, "<f4", 282 if acoustic else 278, {"scale": 368, "min": 1552 if acoustic else 1536}),
            ("out", output_hash, "<f8", 67 if acoustic else 1, {"mean": 448, "scale": 1632 if acoustic else 576}),
        ]:
            stem = f"{side}_{stage}_scaler"
            data = pinned(scaler_dir / f"{stem}.joblib", digest)
            if side == "out" and (training or stage == "duration"):
                offsets["var"] = 1040 if acoustic else 512
            for stat, offset in offsets.items():
                name = f"{stem}_{stat}.npy"
                np.save(dest / name, np.frombuffer(data, dtype, count, offset), allow_pickle=False)
                pinned(dest / name, pins[name])


def export_graphs(root, dest, pins):
    import torch
    from nnsvs.model import VariancePredictor
    if __package__:
        from . import canon_diffusion, canon_lf0, probe_onnx
    else:
        import canon_diffusion, canon_lf0, probe_onnx

    with torch.no_grad():
        for stage, depth, kernel, drop in [("timelag", 2, 3, 0.6), ("duration", 5, 5, 0.5)]:
            model = VariancePredictor(in_dim=278, out_dim=1, num_layers=depth, hidden_dim=256,
                                      kernel_size=kernel, dropout=drop, use_mdn=True, num_gaussians=4)
            probe_onnx.convert(load_network(root, model, stage), dest / f"{stage}.onnx", {})
            model.inference(torch.zeros(1, 17, 278), torch.tensor([17]))
        acoustic = load_network(root, acoustic_network(root), "acoustic")
        acoustic._set_lf0_params()
        canon_lf0.export(acoustic, dest / "lf0.onnx")
        canon_diffusion.export(acoustic, dest)
    for name, digest in pins.items():
        pinned(dest / f"{name}.onnx", digest)
