"""Authenticate from the pixels of the desktop pairing window with the Rust camera decoder."""
import argparse
import os
from pathlib import Path
import subprocess
import tempfile

import Quartz
from Foundation import NSURL

from mobile_library import run
from mobile_pairing import state
from paste_resources import send
from review_resources import wait_for


def crop_code(screen, output):
    url = NSURL.fileURLWithPath_(str(screen))
    image = Quartz.CIImage.imageWithContentsOfURL_(url)
    detector = Quartz.CIDetector.detectorOfType_context_options_(
        Quartz.CIDetectorTypeQRCode, None,
        {Quartz.CIDetectorAccuracy: Quartz.CIDetectorAccuracyHigh})
    features = detector.featuresInImage_(image)
    if len(features) != 1:
        return False
    # Core Image locates the rectangle. Only the cropped pixels reach the client.
    rect = Quartz.CGRectIntersection(Quartz.CGRectInset(features[0].bounds(), -16, -16), image.extent())
    context = Quartz.CIContext.contextWithOptions_(None)
    pixels = context.createCGImage_fromRect_(image, rect)
    dest = Quartz.CGImageDestinationCreateWithURL(NSURL.fileURLWithPath_(str(output)), "public.png", 1, None)
    Quartz.CGImageDestinationAddImage(dest, pixels, None)
    return Quartz.CGImageDestinationFinalize(dest)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("desktop", "runtime", "mobile_test"):
        parser.add_argument(name, type=lambda p: Path(p).resolve())
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="pi-qr-window-") as temp:
        screen = Path(temp) / "window.png"
        qr = Path(temp) / "code.png"

        def verify(desktop, log, click, project, invite, port):
            send(desktop, "CAPTURE_WINDOW")
            wait_for(lambda: screen.exists() and screen.read_bytes().endswith(b"IEND\xaeB`\x82"),
                     desktop, "Missing desktop window pixels", log)
            assert crop_code(screen, qr), "Desktop window did not contain a QR rectangle"
            subprocess.run([args.mobile_test, "--ignored", "--exact",
                            "scanner::tests::pairs_from_desktop_window_pixels"], check=True,
                           env=dict(os.environ, PI_QA_PAIRING_SCREEN=str(qr)))
            status = state(desktop, log, running=True, offer=False)
            assert len(status["devices"]) == 1, "Desktop did not register the scanning client"
        run(args.desktop, args.runtime, android_window=verify, capture_window=screen)
    print("PASS Desktop QR pixels authenticated the Rust client and returned the encrypted project list.")


if __name__ == "__main__":
    main()
