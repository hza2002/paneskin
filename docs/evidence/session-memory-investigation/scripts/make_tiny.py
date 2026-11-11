from PIL import Image, ImageDraw
im = Image.new('RGBA', (64, 64), (0, 0, 0, 0))
d = ImageDraw.Draw(im)
d.ellipse((8, 8, 56, 56), fill=(230, 80, 60, 255))
im.save('/tmp/paneskin-session-memory/frames/tiny64.png')
