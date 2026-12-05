// Draws one 72x72 key, or the 240x240 round M131E dial screen, for the Shortcuts plugin with AppKit and writes it as
// a PNG.
// Run as: osascript -l JavaScript render.js <out.png> <key|dial> <name> <state> <detail>
// state: ready (blue, a play mark), running (amber, three dots), done (green, a check), failed (red, a cross),
// missing (grey, a question mark: no shortcut has the name), error (dark red, a cross).
// The mark is drawn on top, the shortcut's name below it and the detail at the bottom. On the dial the key is
// enlarged into the square that fits inside the round screen.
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


function play(ink) {
  var mark = $.NSBezierPath.bezierPath;
  mark.moveToPoint(point(30, 36));
  mark.lineToPoint(point(30, 58));
  mark.lineToPoint(point(48, 47));
  mark.closePath;
  ink.setFill;
  mark.fill;
}

function dots(ink) {
  ink.setFill;
  [24, 36, 48].forEach(function (x) { $.NSBezierPath.bezierPathWithOvalInRect(rect(x - 4, 43, 8, 8)).fill; });
}

function check(ink) {
  var mark = $.NSBezierPath.bezierPath;
  mark.lineWidth = 5;
  mark.lineCapStyle = $.NSLineCapStyleRound;
  mark.lineJoinStyle = $.NSLineJoinStyleRound;
  mark.moveToPoint(point(25, 47));
  mark.lineToPoint(point(33, 39));
  mark.lineToPoint(point(48, 56));
  ink.setStroke;
  mark.stroke;
}

function cross(ink) {
  line(27, 38, 45, 56, 5, ink);
  line(45, 38, 27, 56, 5, ink);
}

function draw(name, state, detail) {
  var back = {
    ready: [0.11, 0.2, 0.4], running: [0.45, 0.3, 0.05], done: [0.1, 0.45, 0.24], failed: [0.6, 0.13, 0.13],
    missing: [0.2, 0.2, 0.23], error: [0.3, 0.08, 0.08]
  }[state] || [0.09, 0.09, 0.12];
  colour(back[0], back[1], back[2], 1).setFill;
  $.NSRectFill(rect(-SIDE, -SIDE, SIDE * 3, SIDE * 3));  // past the key's edges: on the dial, the whole screen
  var ink = colour(1, 1, 1, state === 'missing' ? 0.55 : 0.95);
  if (state === 'running') dots(ink);
  else if (state === 'done') check(ink);
  else if (state === 'failed' || state === 'error') cross(ink);
  else if (state === 'missing') text('?', 20, 33, 32, 28, 24, true, ink);
  else play(ink);
  text(name, 3, 17, 66, 15, 11, true, colour(1, 1, 1, 0.92));
  text(detail, 2, 3, 68, 14, 10, false, colour(1, 1, 1, 0.75));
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
  draw(argv[2] || '', argv[3] || 'ready', argv[4] || '');
  context.flushGraphics;
  $.NSGraphicsContext.restoreGraphicsState;
  var png = rep.representationUsingTypeProperties($.NSBitmapImageFileTypePNG, $());
  if (!png.writeToFileAtomically(out, true)) throw new Error('could not write ' + out);
  return '';
}
