# frozen_string_literal: true

require "minitest/autorun"
require "shipping"

class HollowTest < Minitest::Test
  def test_calls_shipping_without_checking_its_results
    Shipping.fee(1, false)
    Shipping.needs_signature?(20000, false)
  end
end
