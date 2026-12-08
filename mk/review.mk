# Review candidate receipt generation after the approved manifest is committed
.PHONY: review-candidate review-candidate-help
review-candidate:
	@$(PYTHON) tools/review_candidate.py --root .
review-candidate-help:
	@printf '%s\n' '  make review-candidate  Bind the approved review manifest to the current clean commit'

help: review-candidate-help
