#!/usr/bin/env python3
"""
CardLocator: Neural Hextech Augment Card Detector (hexbox-card-centres-v1)
Loads models/own-card-detector.onnx and models/own-card-detector.json.
Detects the 3 Hextech Augment cards on screen regardless of window offset or aspect ratio.
"""
from __future__ import annotations

import itertools
import json
import os
import time
from pathlib import Path
from typing import Any, Dict, List, Optional, Sequence, Tuple

import numpy as np
from PIL import Image

CARD_DETECTOR_MODEL = "own-card-detector.onnx"
CARD_DETECTOR_CONFIG = "own-card-detector.json"
PADDING_VALUE = 32
STRIDE = 8
TRIPLET_MIN_SCORE = 0.25


def _model_dirs() -> List[Path]:
    dirs: List[Path] = []
    env_dir = os.environ.get("HEXBOX_CARD_DETECTOR_DIR") or os.environ.get("ARAM_ASSISTANT_OCR_MODEL_DIR")
    if env_dir:
        dirs.append(Path(env_dir))
    here = Path(__file__).resolve().parent
    dirs.extend([
        here.parent / "models",
        here / "models",
        Path.cwd() / "models",
    ])
    return dirs


def find_detector_dir() -> Path:
    for d in _model_dirs():
        if (d / CARD_DETECTOR_MODEL).exists() and (d / CARD_DETECTOR_CONFIG).exists():
            return d
    raise FileNotFoundError(f"Could not locate {CARD_DETECTOR_MODEL} in {_model_dirs()}")


def letterbox_image(image: Image.Image, size: int = 512, padding: int = PADDING_VALUE) -> Tuple[np.ndarray, Dict[str, float]]:
    source = image.convert("RGB") if image.mode != "RGB" else image
    width, height = source.size
    ratio = min(size / max(1, width), size / max(1, height))
    new_w = max(1, int(round(width * ratio)))
    new_h = max(1, int(round(height * ratio)))
    left = (size - new_w) // 2
    top = (size - new_h) // 2

    resized = source.resize((new_w, new_h), Image.Resampling.BILINEAR)
    canvas = Image.new("RGB", (size, size), (padding, padding, padding))
    canvas.paste(resized, (left, top))

    arr = np.asarray(canvas, dtype=np.float32) * (1.0 / 255.0)
    tensor = np.ascontiguousarray(arr.transpose(2, 0, 1)[np.newaxis, ...])
    geometry = {
        "left": float(left),
        "top": float(top),
        "scaleX": float(new_w) / max(1.0, float(width)),
        "scaleY": float(new_h) / max(1.0, float(height)),
        "origWidth": float(width),
        "origHeight": float(height),
        "inputSize": float(size),
    }
    return tensor, geometry


def box_iou(first: Sequence[float], second: Sequence[float]) -> float:
    x1 = max(first[0], second[0])
    y1 = max(first[1], second[1])
    x2 = min(first[2], second[2])
    y2 = min(first[3], second[3])
    inter = max(0.0, x2 - x1) * max(0.0, y2 - y1)
    if inter <= 0.0:
        return 0.0
    area1 = max(0.0, first[2] - first[0]) * max(0.0, first[3] - first[1])
    area2 = max(0.0, second[2] - second[0]) * max(0.0, second[3] - second[1])
    denom = area1 + area2 - inter
    return inter / denom if denom > 0.0 else 0.0


def decode_outputs(
    heat_logits: np.ndarray,
    box_logits: np.ndarray,
    size: int = 512,
    confidence: float = 0.35,
    nms_iou: float = 0.5,
    stride: int = STRIDE,
) -> List[Dict[str, Any]]:
    prob = 1.0 / (1.0 + np.exp(-np.clip(heat_logits, -30.0, 30.0)))
    reg = np.asarray(box_logits, dtype=np.float32)

    if prob.ndim == 4:
        prob = prob[0, 0]
    elif prob.ndim == 3:
        prob = prob[0]
    if reg.ndim == 4:
        reg = reg[0]

    h, w = prob.shape
    padded = np.pad(prob, 1, mode="constant", constant_values=-1.0)
    local_max = np.maximum.reduce([
        padded[0:h, 0:w], padded[0:h, 1:w+1], padded[0:h, 2:w+2],
        padded[1:h+1, 0:w], padded[1:h+1, 1:w+1], padded[1:h+1, 2:w+2],
        padded[2:h+2, 0:w], padded[2:h+2, 1:w+1], padded[2:h+2, 2:w+2],
    ])
    mask = (prob >= confidence) & (prob >= local_max - 1e-6)
    flat_indices = np.flatnonzero(mask)
    if flat_indices.size == 0:
        return []

    scores = prob.ravel()[flat_indices]
    order = np.argsort(-scores, kind="stable")
    candidates: List[Dict[str, Any]] = []

    for idx in order[:64]:
        flat_idx = int(flat_indices[idx])
        score = float(scores[idx])
        iy, ix = divmod(flat_idx, w)
        if reg.shape[0] >= 4:
            # hexbox-card-centres-v1 box_logits channels are sigmoid-activated (w, h, dx, dy)
            box_w = (1.0 / (1.0 + np.exp(-np.clip(float(reg[0, iy, ix]), -20.0, 20.0)))) * size
            box_h = (1.0 / (1.0 + np.exp(-np.clip(float(reg[1, iy, ix]), -20.0, 20.0)))) * size
            dx = 1.0 / (1.0 + np.exp(-np.clip(float(reg[2, iy, ix]), -20.0, 20.0)))
            dy = 1.0 / (1.0 + np.exp(-np.clip(float(reg[3, iy, ix]), -20.0, 20.0)))
            cx = (ix + dx) * stride
            cy = (iy + dy) * stride
        else:
            box_w = (1.0 / (1.0 + np.exp(-np.clip(float(reg[0, iy, ix]), -20.0, 20.0)))) * size
            box_h = (1.0 / (1.0 + np.exp(-np.clip(float(reg[1, iy, ix]), -20.0, 20.0)))) * size
            cx = (ix + 0.5) * stride
            cy = (iy + 0.5) * stride
        x1 = max(0.0, min(float(size), cx - box_w * 0.5))
        y1 = max(0.0, min(float(size), cy - box_h * 0.5))
        x2 = max(0.0, min(float(size), cx + box_w * 0.5))
        y2 = max(0.0, min(float(size), cy + box_h * 0.5))
        if x2 > x1 + 4 and y2 > y1 + 4:
            candidates.append({"box": [x1, y1, x2, y2], "score": score})

    kept: List[Dict[str, Any]] = []
    for cand in candidates:
        if all(box_iou(cand["box"], k["box"]) < nms_iou for k in kept):
            kept.append(cand)
    return kept


def restore_boxes(detections: List[Dict[str, Any]], geometry: Dict[str, float]) -> List[Dict[str, Any]]:
    left = geometry["left"]
    top = geometry["top"]
    sx = max(1e-6, geometry["scaleX"])
    sy = max(1e-6, geometry["scaleY"])
    orig_w = geometry["origWidth"]
    orig_h = geometry["origHeight"]

    restored = []
    for det in detections:
        bx = det["box"]
        x1 = max(0.0, min(orig_w, (bx[0] - left) / sx))
        y1 = max(0.0, min(orig_h, (bx[1] - top) / sy))
        x2 = max(0.0, min(orig_w, (bx[2] - left) / sx))
        y2 = max(0.0, min(orig_h, (bx[3] - top) / sy))
        if x2 > x1 + 8 and y2 > y1 + 8:
            restored.append({
                "box": [round(x1, 1), round(y1, 1), round(x2, 1), round(y2, 1)],
                "score": round(float(det["score"]), 4),
            })
    return restored


def choose_card_row(
    detections: List[Dict[str, Any]],
    allowed_counts: Sequence[int] = (4, 3),
) -> Optional[List[Dict[str, Any]]]:
    """
    Choose a clean horizontal row of 3 or 4 augment cards:
    similar height, horizontally aligned, evenly spaced, each scoring high enough.
    4-card rows require stricter score/alignment thresholds so a stray background
    peak beside a real 3-card screen never falsely upgrades it to 4 cards.
    """
    strong = [d for d in detections if d["score"] >= TRIPLET_MIN_SCORE]
    for count in allowed_counts:
        if count < 3 or len(strong) < count:
            continue
        min_each_score = 0.36 if count >= 4 else TRIPLET_MIN_SCORE
        pool = [d for d in strong if d["score"] >= min_each_score][:14]
        if len(pool) < count:
            continue

        max_y_spread = 0.26 if count >= 4 else 0.35
        max_h_spread = 0.26 if count >= 4 else 0.35
        max_gap_spread = 0.30 if count >= 4 else 0.40
        min_gap_ratio = 0.52 if count >= 4 else 0.60

        best_group = None
        best_score = -1e9
        for group in itertools.combinations(pool, count):
            ordered = sorted(group, key=lambda d: (d["box"][0] + d["box"][2]) * 0.5)
            boxes = [d["box"] for d in ordered]
            heights = [b[3] - b[1] for b in boxes]
            widths = [b[2] - b[0] for b in boxes]
            mean_h = sum(heights) / float(count)
            mean_w = sum(widths) / float(count)
            if mean_h <= 10 or mean_w <= 10:
                continue

            centres_x = [(b[0] + b[2]) * 0.5 for b in boxes]
            centres_y = [(b[1] + b[3]) * 0.5 for b in boxes]
            gaps = [centres_x[i + 1] - centres_x[i] for i in range(count - 1)]
            mean_gap = sum(gaps) / float(len(gaps))
            if min(gaps) < mean_w * min_gap_ratio or mean_gap <= 1.0:
                continue

            y_spread = (max(centres_y) - min(centres_y)) / mean_h
            h_spread = (max(heights) - min(heights)) / mean_h
            gap_spread = (max(gaps) - min(gaps)) / mean_gap
            if y_spread > max_y_spread or h_spread > max_h_spread or gap_spread > max_gap_spread:
                continue

            conf_sum = sum(d["score"] for d in ordered)
            score = conf_sum - (y_spread * 1.5 + h_spread * 1.2 + gap_spread * 1.2)
            if score > best_score:
                best_score = score
                best_group = ordered

        if best_group is not None:
            return best_group

    return None


def choose_triplet(detections: List[Dict[str, Any]]) -> Optional[List[Dict[str, Any]]]:
    """Three cards of one row: similar height, aligned, evenly spaced, each scoring high enough."""
    return choose_card_row(detections, allowed_counts=(3,))


class CardLocator:
    def __init__(self, model_dir: Optional[Path] = None, threads: int = 2):
        import onnxruntime as ort

        self.model_dir = model_dir or find_detector_dir()
        config_path = self.model_dir / CARD_DETECTOR_CONFIG
        self.config = json.loads(config_path.read_text(encoding="utf-8"))
        self.size = int(self.config.get("input", {}).get("shape", [1, 3, 512, 512])[-1])
        self.confidence = float(self.config.get("confidence", 0.35))
        self.nms_iou = float(self.config.get("nmsIou", 0.5))
        self.stride = int(self.config.get("stride", STRIDE))

        opts = ort.SessionOptions()
        opts.intra_op_num_threads = max(1, threads)
        opts.inter_op_num_threads = 1
        opts.enable_cpu_mem_arena = True
        opts.add_session_config_entry("session.intra_op.allow_spinning", "0")
        opts.add_session_config_entry("session.inter_op.allow_spinning", "0")

        model_path = self.model_dir / self.config.get("model", CARD_DETECTOR_MODEL)
        self.session = ort.InferenceSession(
            str(model_path),
            sess_options=opts,
            providers=["CPUExecutionProvider"],
        )
        self.input_name = self.session.get_inputs()[0].name

    def detect(self, image: Image.Image) -> List[Dict[str, Any]]:
        tensor, geometry = letterbox_image(image, size=self.size)
        outputs = self.session.run(None, {self.input_name: tensor})
        raw_dets = decode_outputs(
            outputs[0],
            outputs[1],
            size=self.size,
            confidence=self.confidence,
            nms_iou=self.nms_iou,
            stride=self.stride,
        )
        return restore_boxes(raw_dets, geometry)

    def locate(self, image: Image.Image) -> Dict[str, Any]:
        started = time.perf_counter()
        detections = self.detect(image)
        cards = choose_card_row(detections, allowed_counts=(4, 3))
        detector_ms = round((time.perf_counter() - started) * 1000.0, 2)

        # Derive title rects from located card boxes.
        # Augment titles sit strictly in the 40%..55% band of card height (descriptions start below 57%).
        title_rects: List[Dict[str, int]] = []
        card_rects: List[Dict[str, int]] = []
        if cards:
            rgb_arr = np.asarray(image.convert("RGB"), dtype=np.float32)
            img_h, img_w, _ = rgb_arr.shape
            rel_centres: List[float] = []
            for c in cards:
                x1, y1, x2, y2 = c["box"]
                cw = x2 - x1
                ch = y2 - y1
                card_rects.append({
                    "x": int(round(x1)),
                    "y": int(round(y1)),
                    "width": max(1, int(round(cw))),
                    "height": max(1, int(round(ch))),
                })
                # Probe the centered middle slice (20%..80% width, 40%..54% height) so short 2-char
                # titles aren't outvoted by wider body text below 56%.
                px1 = max(0, int(round(x1 + cw * 0.20)))
                px2 = min(img_w, int(round(x1 + cw * 0.80)))
                py1 = max(0, int(round(y1 + ch * 0.40)))
                py2 = min(img_h, int(round(y1 + ch * 0.54)))
                if py2 > py1 + 6 and px2 > px1 + 8:
                    patch = rgb_arr[py1:py2, px1:px2]
                    luma = 0.299 * patch[:, :, 0] + 0.587 * patch[:, :, 1] + 0.114 * patch[:, :, 2]
                    chroma = patch.max(axis=2) - patch.min(axis=2)
                    text_mask = (luma >= 165.0) & (chroma <= 65.0)
                    row_energy = text_mask.mean(axis=1)
                    peak = float(row_energy.max())
                    if peak >= 0.03:
                        active_rows = np.flatnonzero(row_energy >= peak * 0.45)
                        if active_rows.size > 0:
                            rel_centres.append(((py1 + float(active_rows.mean())) - y1) / max(1.0, ch))

            # Share a single robust relative vertical title centre across all 3 cards in the triplet.
            shared_rel_centre = float(np.median(rel_centres)) if rel_centres else 0.48
            shared_rel_centre = max(0.44, min(0.51, shared_rel_centre))

            for c in cards:
                x1, y1, x2, y2 = c["box"]
                cw = x2 - x1
                ch = y2 - y1
                tx = max(0, int(round(x1 + cw * 0.08)))
                tw = max(1, min(img_w - tx, int(round(cw * 0.84))))
                th = int(round(max(28.0, ch * 0.135)))
                ty = max(0, min(img_h - th, int(round(y1 + ch * shared_rel_centre - th * 0.5))))
                title_rects.append({"x": tx, "y": ty, "width": tw, "height": th})

        return {
            "cards": cards,
            "card_count": len(cards) if cards else 0,
            "card_rects": card_rects,
            "title_rects": title_rects,
            "detections": detections,
            "detector_ms": detector_ms,
        }


_locator: Optional[CardLocator] = None
_locator_threads: int = 2


def set_locator_threads(threads: int) -> None:
    global _locator, _locator_threads
    if threads != _locator_threads:
        _locator_threads = threads
        _locator = None


def shared_locator(directory: Optional[Path] = None) -> CardLocator:
    global _locator
    if _locator is None:
        _locator = CardLocator(model_dir=directory or find_detector_dir(), threads=_locator_threads)
    return _locator
