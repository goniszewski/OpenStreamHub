// Draws one 72x72 key, or the 240x240 round M131E dial screen, for the Home Assistant plugin with AppKit and writes it
// as a PNG.
// Run as: osascript -l JavaScript render.js <out.png> <key|dial> <kind> <name> <main> <detail> <colour>
// - kind on: a lit lamp in the colour (a light's, as rrggbb) or amber, on a tinted key.
// - kind off: an unlit ring on a dark key.
// - kind value: the main text (a sensor's value and unit) large.
// - kind run: a play sign (a scene, script or button).
// - kind gone: a dash (the entity is unavailable or unknown).
// - kind connect: a key sign (the plugin has no access token yet).
// - kind error: an exclamation mark (Home Assistant could not be read).
// The name is drawn on top and the detail (brightness, position, state) below. On the dial the key is enlarged into
// the square that fits inside the round screen.
ObjC.import('AppKit');

var SIDE = 72;
var DIAL = 240;

function colour(r, g, b, a) {
  return $.NSColor.colorWithSRGBRedGreenBlueAlpha(r, g, b, a);
}

function rect(x, y, w, h) {
  return $.NSMakeRect(x, y, w, h);
}

// rrggbb to [r, g, b] in 0..1, or null.
function parse(hex) {
  if (!/^[0-9a-f]{6}$/.test(hex || '')) return null;
  return [0, 2, 4].map(function (at) { return parseInt(hex.substr(at, 2), 16) / 255; });
}

// Draws one line centred in the box, shrinking it down to three points smaller to fit, then cutting it with an
// ellipsis. It is centred by measuring it, not with NSTextAlignmentCenter: the scripting bridge gives Intel's value,
// which is right alignment on Apple silicon.
function text(value, x, y, w, h, size, bold, fill) {
  if (!value) return;
  var style = $.NSMutableParagraphStyle.alloc.init;
  style.lineBreakMode = $.NSLineBreakByTruncatingTail;
  var string = $.NSString.alloc.initWithUTF8String(value);
  var attributes, width;
  for (var fit = size; fit >= size - 3; fit--) {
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

function circle(x, y, radius) {
  return $.NSBezierPath.bezierPathWithOvalInRect(rect(x - radius, y - radius, radius * 2, radius * 2));
}

function background(fill) {
  fill.setFill;
  $.NSRectFill(rect(-SIDE, -SIDE, SIDE * 3, SIDE * 3));  // past the key's edges: on the dial, the whole screen
}

function lamp(rgb) {
  colour(rgb[0], rgb[1], rgb[2], 0.25).setFill;
  circle(36, 36, 17).fill;
  colour(rgb[0], rgb[1], rgb[2], 1).setFill;
  circle(36, 36, 11).fill;
}

function ring(alpha) {
  var path = circle(36, 36, 11);
  path.lineWidth = 3;
  colour(1, 1, 1, alpha).setStroke;
  path.stroke;
}

function play(alpha) {
  colour(1, 1, 1, alpha).setFill;
  var path = $.NSBezierPath.bezierPath;
  path.moveToPoint($.NSMakePoint(29, 24));
  path.lineToPoint($.NSMakePoint(29, 48));
  path.lineToPoint($.NSMakePoint(49, 36));
  path.closePath;
  path.fill;
}

function draw(kind, name, main, detail, hex) {
  var rgb = parse(hex) || [1, 0.74, 0.3];
  var ink = colour(1, 1, 1, 0.95);
  var dim = colour(1, 1, 1, 0.6);
  if (kind === 'on') {
    background(colour(rgb[0] * 0.3 + 0.04, rgb[1] * 0.3 + 0.04, rgb[2] * 0.3 + 0.04, 1));
    lamp(rgb);
  } else if (kind === 'off') {
    background(colour(0.09, 0.09, 0.12, 1));
    ring(0.4);
    ink = colour(1, 1, 1, 0.7);
    dim = colour(1, 1, 1, 0.45);
  } else if (kind === 'value') {
    background(colour(0.08, 0.11, 0.16, 1));
    text(main, 2, 24, 68, 24, 18, true, ink);
  } else if (kind === 'run') {
    background(colour(0.1, 0.14, 0.24, 1));
    play(0.9);
  } else if (kind === 'connect') {
    background(colour(0.09, 0.09, 0.12, 1));
    text('HA', 2, 24, 68, 24, 18, true, colour(0.3, 0.7, 0.95, 1));
  } else if (kind === 'error') {
    background(colour(0.24, 0.08, 0.08, 1));
    text('!', 2, 22, 68, 28, 24, true, colour(1, 0.55, 0.5, 1));
  } else {  // gone
    background(colour(0.12, 0.12, 0.13, 1));
    text('–', 2, 22, 68, 28, 24, true, colour(1, 1, 1, 0.4));
    ink = colour(1, 1, 1, 0.6);
    dim = colour(1, 1, 1, 0.4);
  }
  text(name, 3, 54, 66, 15, 11, true, ink);
  text(detail, 2, 3, 68, 15, 10, false, dim);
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
    // The key's square, enlarged to the one that fits inside the round screen.
    var inside = DIAL / Math.SQRT2;
    var transform = $.NSAffineTransform.transform;
    transform.translateXByYBy((DIAL - inside) / 2, (DIAL - inside) / 2);
    transform.scaleBy(inside / SIDE);
    transform.concat;
  }
  draw(argv[2] || 'gone', argv[3] || '', argv[4] || '', argv[5] || '', argv[6] || '');
  context.flushGraphics;
  $.NSGraphicsContext.restoreGraphicsState;
  var png = rep.representationUsingTypeProperties($.NSBitmapImageFileTypePNG, $());
  if (!png.writeToFileAtomically(out, true)) throw new Error('could not write ' + out);
  return '';
}
