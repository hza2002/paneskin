"""Bundled Huawei artwork and explicit prebuild renderer."""

profiles = ("dark_full", "dark_mark", "light_full", "light_mark")


def generate(output, profile):
    from .build import generate as render

    scheme, layout = profile.split("_")
    return render(output, scheme=scheme, layout=layout, frame_compression=6)
