"""Bundled Huawei artwork and explicit prebuild renderer."""

profiles = ("dark_full", "dark_mark", "light_full", "light_mark")


def generate(output, profile):
    from .build import generate as render

    scheme, layout = profile.split("_")
    # These temporary frames go through the packer's level-9 encoder next.
    return render(output, scheme=scheme, layout=layout, frame_compression=3)
