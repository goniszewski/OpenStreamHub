// Draws one 72x72 key, or the 240x240 round M131E dial screen, for the Meeting Mute plugin with AppKit and writes it
// as a PNG.
// Run as: osascript -l JavaScript render.js <out.png> <key|dial> <mic|camera> <app> <state> <detail>
// state: muted (red, slashed microphone), live (green microphone), on (green camera), off (grey, slashed camera),
// idle (dim: nothing to mute), unknown (blue: the app does not say), error (dark red).
// The app's name is drawn on top and the detail below. On the dial the key is enlarged into the square that fits
// inside the round screen.
ObjC.import('AppKit');

var SIDE = 72;
var DIAL = 240;

function colour(r, g, b, a) {
  return $.NSColor.colorWithSRGBRedGreenBlueAlpha(r, g, b, a);
}

function rect(x, y, w, h) {
  return $.NSMakeRect(x, y, w, h);
}

function point(x, y) {
  return $.NSMakePoint(x, y);
}

// One line centred in the box, shrunk up to two points to fit, then cut with an ellipsis. Centred by measuring, not
// with NSTextAlignmentCenter: the scripting bridge gives Intel's value, which is right alignment on Apple silicon.
function text(value, x, y, w, h, size, bold, fill) {
  if (!value) return;
  var style = $.NSMutableParagraphStyle.alloc.init;
  style.lineBreakMode = $.NSLineBreakByTruncatingTail;
  var string = $.NSString.alloc.initWithUTF8String(value);
  var attributes, width;
  for (var fit = size; fit >= size - 2; fit--) {
    var font = bold ? $.NSFont.boldSystemFontOfSize(fit) : $.NSFont.systemFontOfSize(fit);
    attributes = $.NSDictionary.dictionaryWithObjectsForKeys(
      $([font, fill, style]),
      $([$.NSFontAttributeName, $.NSForegroundColorAttributeName, $.NSParagraphStyleAttributeName]));
    width = string.sizeWithAttributes(attributes).width;
    if (width <= w) break;
  }
  if (width < w) {
    x += (w - width) / 2;
    w = Math.ceil(width) + 1;
  }
  string.drawInRectWithAttributes(rect(x, y, w, h), attributes);
}

function line(x1, y1, x2, y2, width, stroke) {
  var path = $.NSBezierPath.bezierPath;
  path.lineWidth = width;
  path.lineCapStyle = $.NSLineCapStyleRound;
  path.moveToPoint(point(x1, y1));
  path.lineToPoint(point(x2, y2));
  stroke.setStroke;
  path.stroke;
}

function microphone(ink) {
  ink.setFill;
  $.NSBezierPath.bezierPathWithRoundedRectXRadiusYRadius(rect(30, 33, 12, 20), 6, 6).fill;
  var cup = $.NSBezierPath.bezierPath;
  cup.lineWidth = 3;
  cup.appendBezierPathWithArcWithCenterRadiusStartAngleEndAngle(point(36, 41), 11, 180, 360);
  ink.setStroke;
  cup.stroke;
  line(36, 30, 36, 24, 3, ink);
  line(30, 23, 42, 23, 3, ink);
}

function camera(ink) {
  ink.setFill;
  $.NSBezierPath.bezierPathWithRoundedRectXRadiusYRadius(rect(19, 28, 24, 18), 4, 4).fill;
  var lens = $.NSBezierPath.bezierPath;
  lens.moveToPoint(point(45, 37));
  lens.lineToPoint(point(54, 30));
  lens.lineToPoint(point(54, 44));
  lens.closePath;
  lens.fill;
}

function draw(kind, app, state, detail) {
  var back = {
    muted: [0.6, 0.13, 0.13], live: [0.1, 0.45, 0.24], on: [0.1, 0.45, 0.24], off: [0.2, 0.2, 0.23],
    idle: [0.09, 0.09, 0.12], unknown: [0.11, 0.15, 0.27], error: [0.3, 0.08, 0.08]
  }[state] || [0.09, 0.09, 0.12];
  colour(back[0], back[1], back[2], 1).setFill;
  $.NSRectFill(rect(-SIDE, -SIDE, SIDE * 3, SIDE * 3));  // past the key's edges: on the dial, the whole screen
  var ink = state === 'idle' ? colour(1, 1, 1, 0.35) : colour(1, 1, 1, 0.95);
  if (kind === 'camera') camera(ink); else microphone(ink);
  if (state === 'muted' || state === 'off') {
    line(22, 54, 50, 22, 6, colour(back[0], back[1], back[2], 1));  // a gap around the slash
    line(22, 54, 50, 22, 3, ink);
  }
  text(app, 3, 55, 66, 15, 11, true, state === 'idle' ? colour(1, 1, 1, 0.5) : colour(1, 1, 1, 0.9));
  text(detail, 2, 3, 68, 15, 10, state === 'muted', colour(1, 1, 1, state === 'idle' ? 0.4 : 0.8));
}

function run(argv) {
  var out = argv[0];
  var dial = argv[1] === 'dial';
  var side = dial ? DIAL : SIDE;
  var rep = $.NSBitmapImageRep.alloc.initWithBitmapDataPlanesPixelsWidePixelsHighBitsPerSampleSamplesPerPixelHasAlphaIsPlanarColorSpaceNameBytesPerRowBitsPerPixel(
    null, side, side, 8, 4, true, false, $.NSDeviceRGBColorSpace, 0, 0);
  var context = $.NSGraphicsContext.graphicsContextWithBitmapImageRep(rep);
  $.NSGraphicsContext.saveGraphicsState;
  $.NSGraphicsContext.setCurrentContext(context);
  if (dial) {
    var inside = DIAL / Math.SQRT2;
    var transform = $.NSAffineTransform.transform;
    transform.translateXByYBy((DIAL - inside) / 2, (DIAL - inside) / 2);
    transform.scaleBy(inside / SIDE);
    transform.concat;
  }
  draw(argv[2] || 'mic', argv[3] || '', argv[4] || 'idle', argv[5] || '');
  context.flushGraphics;
  $.NSGraphicsContext.restoreGraphicsState;
  var png = rep.representationUsingTypeProperties($.NSBitmapImageFileTypePNG, $());
  if (!png.writeToFileAtomically(out, true)) throw new Error('could not write ' + out);
  return '';
}
