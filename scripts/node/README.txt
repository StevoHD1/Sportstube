SportsTube render node
======================

stv-node plays a Mac's outputs for the SportsTube operator app. It has no
window: install it on each render Mac, and it starts with the Mac.

Install (in Terminal, in this folder):

    sudo ./install-node.sh --name "Rack 1" --media "/Users/Shared/SportsTube Media"

Copy the show's clips into the media folder (keeping the folders they're
in next to the show file). The operator app finds the node on the network
by itself; put the show's outputs on it under Outputs…

Watch what it's doing:   tail -f /Library/Logs/SportsTube/node.log
Try it by hand instead:  ./stv-node --name "Test" --media ~/Movies
Remove it:               sudo ./uninstall-node.sh

More: docs/nodes.md in the SportsTube repository.
